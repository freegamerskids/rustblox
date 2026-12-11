//! HttpService JSON, GUID, URL encoding and the request policy gate.
//!
//! The actual socket client is out of scope. [`HttpTransport`] is the only
//! way a request leaves the process, and the service never installs one by
//! itself: with `--http-allow` off every network call raises the documented
//! host-disabled error before a transport is consulted.

use std::collections::BTreeMap;
use std::fmt;
use std::io::{Read, Write};

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;

use crate::error::ServiceError;
use crate::json::{self, DecodeError, EncodeError};
use crate::rng::{DEFAULT_SEED, GuidGenerator};
use crate::value::{Table, TableKey, Value};

/// The external-request budget per minute.
pub const REQUEST_LIMIT: u64 = 500;
/// The documented default timeout in seconds.
pub const DEFAULT_TIMEOUT_SECS: u32 = 30;
/// The maximum request body/response body accepted from a transport.
pub const MAX_HTTP_BODY: usize = 64 * 1024 * 1024;

/// A script context.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Context {
    /// A server script.
    Server,
    /// A client script.
    Client,
}

/// The HTTP methods accepted by `RequestAsync`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpMethod {
    /// GET.
    Get,
    /// HEAD.
    Head,
    /// POST.
    Post,
    /// PUT.
    Put,
    /// DELETE.
    Delete,
    /// OPTIONS.
    Options,
    /// TRACE.
    Trace,
    /// PATCH.
    Patch,
}

impl HttpMethod {
    /// Parses a method name case-insensitively.
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name.to_ascii_uppercase().as_str() {
            "GET" => Self::Get,
            "HEAD" => Self::Head,
            "POST" => Self::Post,
            "PUT" => Self::Put,
            "DELETE" => Self::Delete,
            "OPTIONS" => Self::Options,
            "TRACE" => Self::Trace,
            "PATCH" => Self::Patch,
            _ => return None,
        })
    }

    /// The uppercase wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Head => "HEAD",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Delete => "DELETE",
            Self::Options => "OPTIONS",
            Self::Trace => "TRACE",
            Self::Patch => "PATCH",
        }
    }

    /// Whether a body is forbidden.
    pub fn forbids_body(self) -> bool {
        matches!(self, Self::Get | Self::Head)
    }
}

/// One header value. A secret is never printed.
#[derive(Clone, PartialEq, Eq)]
pub enum HeaderValue {
    /// An ordinary value.
    Text(String),
    /// A secret value used on the wire but redacted in diagnostics.
    Secret(String),
}

impl fmt::Debug for HeaderValue {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Text(value) => value.fmt(formatter),
            Self::Secret(_) => formatter.write_str("Secret(<redacted>)"),
        }
    }
}

impl HeaderValue {
    /// The real value used for the wire request.
    pub fn expose(&self) -> &str {
        match self {
            Self::Text(value) | Self::Secret(value) => value,
        }
    }
}

/// A validated request header. The name is lowercase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpHeader {
    /// Lowercase header name.
    pub name: String,
    /// Header value.
    pub value: HeaderValue,
}

/// A request ready for the transport.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    /// Absolute URL.
    pub url: String,
    /// Method.
    pub method: HttpMethod,
    /// Lowercase headers in sorted order.
    pub headers: Vec<HttpHeader>,
    /// Raw body bytes.
    pub body: Vec<u8>,
    /// Timeout in seconds.
    pub timeout_secs: u32,
}

/// A transport response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportResponse {
    /// HTTP status.
    pub status: u16,
    /// Reason phrase; an empty value uses the standard reason.
    pub status_message: String,
    /// Response headers; names are lowercased and repeats joined by `, `.
    pub headers: Vec<(String, String)>,
    /// Raw body bytes.
    pub body: Vec<u8>,
}

/// The network boundary. No implementation opens a socket by default.
pub trait HttpTransport: fmt::Debug {
    /// Performs one request. An `Err` string is the `request failed` reason.
    fn request(&mut self, request: &HttpRequest) -> Result<TransportResponse, String>;
}

/// A response as the service returns it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    /// True for a 2xx status.
    pub success: bool,
    /// Status code.
    pub status: u16,
    /// Reason phrase.
    pub status_message: String,
    /// Lowercase response headers; repeats joined by `, `.
    pub headers: BTreeMap<String, String>,
    /// Raw body bytes; empty for HEAD.
    pub body: Vec<u8>,
}

/// Validated `RequestAsync` options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequestOptions {
    /// Absolute URL.
    pub url: String,
    /// Method.
    pub method: HttpMethod,
    /// Lowercase headers in sorted order.
    pub headers: Vec<HttpHeader>,
    /// Body bytes.
    pub body: Vec<u8>,
    /// Whether to gzip the body.
    pub compress: bool,
    /// Timeout in seconds.
    pub timeout_secs: u32,
    /// Non-fatal header warnings.
    pub warnings: Vec<String>,
}

impl HttpRequestOptions {
    /// Builds a GET request with the default timeout.
    pub fn get(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            method: HttpMethod::Get,
            headers: Vec::new(),
            body: Vec::new(),
            compress: false,
            timeout_secs: DEFAULT_TIMEOUT_SECS,
            warnings: Vec::new(),
        }
    }

    /// Builds a POST request with the default timeout.
    pub fn post(url: impl Into<String>, body: impl Into<Vec<u8>>) -> Self {
        Self {
            url: url.into(),
            method: HttpMethod::Post,
            headers: Vec::new(),
            body: body.into(),
            compress: false,
            timeout_secs: DEFAULT_TIMEOUT_SECS,
            warnings: Vec::new(),
        }
    }

    /// Adds or replaces a lowercase header.
    pub fn set_header(&mut self, name: &str, value: impl Into<String>) {
        let name = name.to_ascii_lowercase();
        self.headers.retain(|header| header.name != name);
        self.headers.push(HttpHeader {
            name,
            value: HeaderValue::Text(value.into()),
        });
        self.headers
            .sort_by(|left, right| left.name.cmp(&right.name));
    }

    /// Runs the same validation the script-facing path uses.
    pub fn validate(&mut self) -> Result<(), ServiceError> {
        if self.method.forbids_body() && !self.body.is_empty() {
            return Err(ServiceError::symbolic(
                "HttpService",
                "Body is not allowed for GET or HEAD",
            ));
        }
        if self.timeout_secs == 0 || self.timeout_secs > 30 {
            return Err(ServiceError::symbolic(
                "HttpService",
                "Timeout must be between 1 and 30",
            ));
        }
        parse_url(&self.url)?;
        let mut headers = BTreeMap::new();
        for header in self.headers.drain(..) {
            let name = header.name.to_ascii_lowercase();
            if matches!(name.as_str(), "content-length" | "user-agent" | "roblox-id") {
                if !self.warnings.iter().any(|warning| warning.contains(&name)) {
                    self.warnings
                        .push(format!("ignored restricted header {name}"));
                }
                continue;
            }
            headers.insert(name, header.value);
        }
        self.headers = headers
            .into_iter()
            .map(|(name, value)| HttpHeader { name, value })
            .collect();
        Ok(())
    }

    /// Validates and turns the options into a transport request.
    fn into_request(self) -> Result<HttpRequest, ServiceError> {
        let mut body = self.body;
        let mut headers = self.headers;
        if self.compress {
            body = gzip(&body);
            headers.retain(|header| header.name != "content-encoding");
            headers.push(HttpHeader {
                name: "content-encoding".to_owned(),
                value: HeaderValue::Text("gzip".to_owned()),
            });
            headers.sort_by(|left, right| left.name.cmp(&right.name));
        }
        Ok(HttpRequest {
            url: self.url,
            method: self.method,
            headers,
            body,
            timeout_secs: self.timeout_secs,
        })
    }
}

/// Parses and validates a `requestOptions` table.
///
/// The URL is validated last, after the method, body, timeout and headers, so
/// the documented error order is reproduced.
pub fn parse_request_options(value: &Value) -> Result<HttpRequestOptions, ServiceError> {
    let Value::Table(table) = value else {
        return Err(ServiceError::symbolic(
            "HttpService",
            "request options must be a table",
        ));
    };
    let mut options = HttpRequestOptions::get(String::new());
    let mut method_given = None;
    let mut body_given = None;
    let mut compress = false;
    let mut timeout = DEFAULT_TIMEOUT_SECS;
    let mut headers = BTreeMap::<String, HeaderValue>::new();
    for (key, value) in table.entries() {
        let TableKey::String(key) = key else {
            continue;
        };
        let Ok(key) = std::str::from_utf8(key) else {
            continue;
        };
        match key {
            "Url" => match value {
                Value::String(bytes) => {
                    options.url = String::from_utf8(bytes.clone())
                        .map_err(|_| ServiceError::symbolic("HttpService", "invalid Url"))?;
                }
                _ => {
                    return Err(ServiceError::symbolic(
                        "HttpService",
                        "invalid request option Url",
                    ));
                }
            },
            "Method" => match value {
                Value::String(bytes) => {
                    let name = std::str::from_utf8(bytes).map_err(|_| {
                        ServiceError::symbolic("HttpService", "invalid request option Method")
                    })?;
                    method_given = Some(name.to_owned());
                }
                _ => {
                    return Err(ServiceError::symbolic(
                        "HttpService",
                        "invalid request option Method",
                    ));
                }
            },
            "Body" => match value {
                Value::String(bytes) => body_given = Some(bytes.clone()),
                _ => {
                    return Err(ServiceError::symbolic(
                        "HttpService",
                        "invalid request option Body",
                    ));
                }
            },
            "Headers" => match value {
                Value::Table(headers_table) => {
                    parse_headers(headers_table, &mut headers)?;
                }
                _ => {
                    return Err(ServiceError::symbolic(
                        "HttpService",
                        "invalid request option Headers",
                    ));
                }
            },
            "Compress" => match value {
                Value::Bool(value) => compress = *value,
                Value::Number(value) if *value == 0.0 => compress = false,
                Value::Number(value) if *value == 1.0 => compress = true,
                Value::String(bytes) => match bytes.as_slice() {
                    b"None" | b"none" => compress = false,
                    b"Gzip" | b"gzip" => compress = true,
                    _ => {
                        return Err(ServiceError::symbolic(
                            "HttpService",
                            "invalid request option Compress",
                        ));
                    }
                },
                _ => {
                    return Err(ServiceError::symbolic(
                        "HttpService",
                        "invalid request option Compress",
                    ));
                }
            },
            "Timeout" => match value {
                Value::Number(value)
                    if value.is_finite() && value.fract() == 0.0 && *value >= 0.0 =>
                {
                    timeout = *value as u32;
                }
                _ => {
                    return Err(ServiceError::symbolic(
                        "HttpService",
                        "invalid request option Timeout",
                    ));
                }
            },
            _ => {}
        }
    }
    if let Some(method) = method_given {
        options.method = HttpMethod::parse(&method).ok_or_else(|| {
            ServiceError::symbolic("HttpService", format!("unsupported Method {method}"))
        })?;
    }
    options.body = body_given.unwrap_or_default();
    options.compress = compress;
    options.timeout_secs = timeout;
    options.headers = headers
        .into_iter()
        .map(|(name, value)| HttpHeader { name, value })
        .collect();
    for header in &options.headers {
        if matches!(
            header.name.as_str(),
            "content-length" | "user-agent" | "roblox-id"
        ) {
            options
                .warnings
                .push(format!("ignored restricted header {}", header.name));
        }
    }
    options.headers.retain(|header| {
        !matches!(
            header.name.as_str(),
            "content-length" | "user-agent" | "roblox-id"
        )
    });
    options.validate()?;
    Ok(options)
}

fn parse_headers(
    table: &Table,
    headers: &mut BTreeMap<String, HeaderValue>,
) -> Result<(), ServiceError> {
    for (key, value) in table.entries() {
        let TableKey::String(name_bytes) = key else {
            return Err(ServiceError::symbolic(
                "HttpService",
                "invalid request option Headers",
            ));
        };
        let name = std::str::from_utf8(name_bytes)
            .map_err(|_| ServiceError::symbolic("HttpService", "invalid request option Headers"))?;
        if name.is_empty()
            || name
                .bytes()
                .any(|byte| byte.is_ascii_control() || byte == b':')
        {
            return Err(ServiceError::symbolic(
                "HttpService",
                "invalid request option Headers",
            ));
        }
        let value = match value {
            Value::String(bytes) => String::from_utf8(bytes.clone()).map_err(|_| {
                ServiceError::symbolic("HttpService", "invalid request option Headers")
            })?,
            Value::Unsupported(crate::value::UnsupportedType::Secret) => {
                // The host maps Secret to a string before reaching this layer;
                // an unmarked secret cannot carry its value anyway.
                return Err(ServiceError::symbolic(
                    "HttpService",
                    "invalid request option Headers",
                ));
            }
            _ => {
                return Err(ServiceError::symbolic(
                    "HttpService",
                    "invalid request option Headers",
                ));
            }
        };
        // Last value wins for case-insensitive duplicates.
        headers.insert(name.to_ascii_lowercase(), HeaderValue::Text(value));
    }
    Ok(())
}

fn parse_url(url: &str) -> Result<(), ServiceError> {
    let Some((scheme, rest)) = url.split_once("://") else {
        return Err(ServiceError::symbolic("HttpService", "invalid Url"));
    };
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(ServiceError::symbolic(
            "HttpService",
            "URL scheme must be http or https",
        ));
    }
    if rest.is_empty() {
        return Err(ServiceError::symbolic("HttpService", "invalid Url"));
    }
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() {
        return Err(ServiceError::symbolic("HttpService", "invalid Url"));
    }
    if authority.contains('@') {
        return Err(ServiceError::symbolic(
            "HttpService",
            format!("URL is not allowed: {url}"),
        ));
    }
    let (host, port) = split_authority(authority)
        .ok_or_else(|| ServiceError::symbolic("HttpService", "invalid Url"))?;
    if host.is_empty() {
        return Err(ServiceError::symbolic("HttpService", "invalid Url"));
    }
    let port = port.unwrap_or(if scheme == "https" { 443 } else { 80 });
    if (port < 1024 && port != 80 && port != 443) || port == 1194 {
        return Err(ServiceError::symbolic(
            "HttpService",
            format!("URL is not allowed: {url}"),
        ));
    }
    let _ = (scheme, host, port);
    Ok(())
}

fn split_authority(authority: &str) -> Option<(&str, Option<u16>)> {
    if let Some(rest) = authority.strip_prefix('[') {
        let end = rest.find(']')?;
        let host = &authority[..end + 2];
        let after = &authority[end + 2..];
        if after.is_empty() {
            return Some((host, None));
        }
        let port = after.strip_prefix(':')?.parse().ok()?;
        return Some((host, Some(port)));
    }
    match authority.rsplit_once(':') {
        Some((host, port))
            if !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit()) =>
        {
            Some((host, Some(port.parse().ok()?)))
        }
        _ => Some((authority, None)),
    }
}

/// Percent-encodes UTF-8 bytes outside the RFC 3986 unreserved set.
pub fn url_encode(input: &str) -> String {
    url_encode_bytes(input.as_bytes())
}

/// Percent-encodes an arbitrary byte string. Luau strings are byte strings,
/// so the host uses this entry point when the input may not be valid UTF-8.
pub fn url_encode_bytes(input: &[u8]) -> String {
    let mut output = String::with_capacity(input.len());
    for byte in input {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            output.push(char::from(*byte));
        } else {
            output.push('%');
            output.push(
                char::from_digit(u32::from(byte >> 4), 16)
                    .expect("hex")
                    .to_ascii_uppercase(),
            );
            output.push(
                char::from_digit(u32::from(byte & 0x0f), 16)
                    .expect("hex")
                    .to_ascii_uppercase(),
            );
        }
    }
    output
}

/// Converts a JSON encode failure to its script-facing error.
pub fn json_encode_error(error: EncodeError) -> ServiceError {
    split_error(&error.to_string())
}

/// Converts a JSON decode failure to its script-facing error.
pub fn json_decode_error(error: DecodeError) -> ServiceError {
    split_error(&error.to_string())
}

fn split_error(text: &str) -> ServiceError {
    match text.split_once(": ") {
        Some((name, message)) => ServiceError::symbolic(name, message),
        None => ServiceError::symbolic("HttpService", text),
    }
}

/// The HttpService endpoint.
pub struct HttpService {
    http_enabled: bool,
    host_allow: bool,
    transport: Option<Box<dyn HttpTransport>>,
    seed: u64,
    guid: GuidGenerator,
    budget: RequestBudget,
}

impl fmt::Debug for HttpService {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HttpService")
            .field("http_enabled", &self.http_enabled)
            .field("host_allow", &self.host_allow)
            .field("transport", &self.transport)
            .finish_non_exhaustive()
    }
}

impl HttpService {
    /// Creates a service at `now_ms` with the default GUID seed.
    pub fn new(http_enabled: bool, host_allow: bool, now_ms: i64) -> Self {
        Self::with_seed(http_enabled, host_allow, DEFAULT_SEED, now_ms)
    }

    /// Creates a service with an explicit GUID seed.
    pub fn with_seed(http_enabled: bool, host_allow: bool, seed: u64, now_ms: i64) -> Self {
        Self {
            http_enabled,
            host_allow,
            transport: None,
            seed,
            guid: GuidGenerator::new(seed),
            budget: RequestBudget::new(now_ms),
        }
    }

    /// The script-visible `HttpEnabled` value.
    pub fn http_enabled(&self) -> bool {
        self.http_enabled
    }

    /// Host-only `HttpEnabled` write.
    pub fn set_http_enabled(&mut self, enabled: bool) {
        self.http_enabled = enabled;
    }

    /// Whether the host allows real requests at all.
    pub fn host_allow(&self) -> bool {
        self.host_allow
    }

    /// Installs a transport. The host does this only when it wants a fake or
    /// a real client; `rbx-services` never creates one.
    pub fn set_transport(&mut self, transport: Option<Box<dyn HttpTransport>>) {
        self.transport = transport;
    }

    /// The GUID seed.
    pub fn seed(&self) -> u64 {
        self.seed
    }

    /// `JSONEncode`.
    pub fn json_encode(&self, value: &Value) -> Result<String, ServiceError> {
        json::encode(value).map_err(json_encode_error)
    }

    /// `JSONDecode`.
    pub fn json_decode(&self, input: &[u8]) -> Result<Value, ServiceError> {
        json::decode(input).map_err(json_decode_error)
    }

    /// `GenerateGUID`.
    pub fn generate_guid(&mut self, wrap_in_curly_braces: bool) -> String {
        self.guid.next_guid(wrap_in_curly_braces)
    }

    /// `UrlEncode`.
    pub fn url_encode(&self, input: &str) -> String {
        url_encode(input)
    }

    /// `UrlEncode` for a Luau byte string that may not be valid UTF-8.
    pub fn url_encode_bytes(&self, input: &[u8]) -> String {
        url_encode_bytes(input)
    }

    /// Checks the three network gates in their documented order.
    pub fn check_network_gates(&self, context: Context) -> Result<(), ServiceError> {
        if context == Context::Client {
            return Err(ServiceError::symbolic(
                "HttpService",
                "HTTP requests can only be made from the server",
            ));
        }
        if !self.http_enabled {
            return Err(ServiceError::symbolic(
                "HttpService",
                "HTTP requests are not enabled.",
            ));
        }
        if !self.host_allow {
            return Err(ServiceError::symbolic(
                "HttpService",
                "HTTP requests are disabled by the host.",
            ));
        }
        Ok(())
    }

    /// `RequestAsync` over a model table.
    pub fn request_async(
        &mut self,
        now_ms: i64,
        context: Context,
        options: &Value,
    ) -> Result<HttpResponse, ServiceError> {
        self.check_network_gates(context)?;
        let options = parse_request_options(options)?;
        self.request_validated(now_ms, context, options)
    }

    /// Executes already-validated options after checking the gates again.
    pub fn request_validated(
        &mut self,
        now_ms: i64,
        context: Context,
        options: HttpRequestOptions,
    ) -> Result<HttpResponse, ServiceError> {
        self.check_network_gates(context)?;
        if !self.budget.try_take(now_ms) {
            return Err(ServiceError::symbolic(
                "HttpService",
                "requests exceeded the limit of 500 requests per minute",
            ));
        }
        let request = options.into_request()?;
        let Some(transport) = self.transport.as_mut() else {
            return Err(ServiceError::symbolic(
                "HttpService",
                "request failed: no transport installed",
            ));
        };
        let response = transport.request(&request).map_err(|reason| {
            ServiceError::symbolic("HttpService", format!("request failed: {reason}"))
        })?;
        let mut headers = BTreeMap::<String, String>::new();
        for (name, value) in response.headers {
            let name = name.to_ascii_lowercase();
            headers
                .entry(name)
                .and_modify(|existing| {
                    existing.push_str(", ");
                    existing.push_str(&value);
                })
                .or_insert(value);
        }
        let mut body = response.body;
        if headers.iter().any(|(name, value)| {
            name.eq_ignore_ascii_case("content-encoding")
                && value.to_ascii_lowercase().contains("gzip")
        }) {
            body = gunzip(&body).map_err(|reason| {
                ServiceError::symbolic("HttpService", format!("request failed: {reason}"))
            })?;
            headers.remove("content-encoding");
        }
        if request.method == HttpMethod::Head {
            body.clear();
        }
        let status_message = if response.status_message.is_empty() {
            standard_reason(response.status).to_owned()
        } else {
            response.status_message
        };
        Ok(HttpResponse {
            success: (200..=299).contains(&response.status),
            status: response.status,
            status_message,
            headers,
            body,
        })
    }

    /// `GetAsync`. Returns the body, including from a non-2xx response.
    pub fn get_async(
        &mut self,
        now_ms: i64,
        context: Context,
        url: &str,
        headers: Vec<HttpHeader>,
    ) -> Result<Vec<u8>, ServiceError> {
        self.check_network_gates(context)?;
        let mut options = HttpRequestOptions::get(url);
        options.headers = headers;
        options.validate()?;
        let response = self.request_validated(now_ms, context, options)?;
        Ok(response.body)
    }

    /// `PostAsync`.
    #[allow(clippy::too_many_arguments)]
    pub fn post_async(
        &mut self,
        now_ms: i64,
        context: Context,
        url: &str,
        data: &[u8],
        content_type: &str,
        compress: bool,
        headers: Vec<HttpHeader>,
    ) -> Result<Vec<u8>, ServiceError> {
        self.check_network_gates(context)?;
        let mut options = HttpRequestOptions::post(url, data.to_vec());
        options.compress = compress;
        options.headers = headers;
        options.set_header("content-type", content_type);
        options.validate()?;
        let response = self.request_validated(now_ms, context, options)?;
        Ok(response.body)
    }
}

#[derive(Debug)]
struct RequestBudget {
    tokens: u64,
    remainder: u64,
    last_ms: i64,
}

impl RequestBudget {
    fn new(now_ms: i64) -> Self {
        Self {
            tokens: REQUEST_LIMIT,
            remainder: 0,
            last_ms: now_ms,
        }
    }

    fn try_take(&mut self, now_ms: i64) -> bool {
        if now_ms > self.last_ms {
            let elapsed = (now_ms - self.last_ms) as u128;
            let total = u128::from(REQUEST_LIMIT) * elapsed + u128::from(self.remainder);
            self.tokens =
                (u128::from(self.tokens) + total / 60).min(u128::from(REQUEST_LIMIT)) as u64;
            self.remainder = (total % 60) as u64;
            self.last_ms = now_ms;
        } else if now_ms < self.last_ms {
            self.last_ms = now_ms;
        }
        if self.tokens >= 1 {
            self.tokens -= 1;
            true
        } else {
            false
        }
    }
}

fn gzip(input: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    if encoder.write_all(input).is_ok() {
        encoder.finish().unwrap_or_default()
    } else {
        Vec::new()
    }
}

fn gunzip(input: &[u8]) -> Result<Vec<u8>, String> {
    let decoder = GzDecoder::new(input);
    let mut output = Vec::new();
    decoder
        .take(MAX_HTTP_BODY as u64 + 1)
        .read_to_end(&mut output)
        .map_err(|error| error.to_string())?;
    if output.len() > MAX_HTTP_BODY {
        return Err("response body is too large".to_owned());
    }
    Ok(output)
}

fn standard_reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        410 => "Gone",
        418 => "I'm a teapot",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::TableKey;

    fn object(entries: &[(&str, Value)]) -> Value {
        Value::Table(Table::from_entries(
            entries
                .iter()
                .map(|(key, value)| (TableKey::str(key), value.clone())),
        ))
    }

    #[derive(Debug)]
    struct Fake {
        response: Option<TransportResponse>,
        captured: Option<HttpRequest>,
        error: Option<String>,
    }

    impl HttpTransport for Fake {
        fn request(&mut self, request: &HttpRequest) -> Result<TransportResponse, String> {
            self.captured = Some(request.clone());
            match &self.response {
                Some(response) => Ok(response.clone()),
                None => Err(self.error.clone().unwrap_or_else(|| "fake".to_owned())),
            }
        }
    }

    fn fake_response(status: u16, body: &[u8], headers: Vec<(&str, &str)>) -> Fake {
        Fake {
            response: Some(TransportResponse {
                status,
                status_message: String::new(),
                headers: headers
                    .into_iter()
                    .map(|(name, value)| (name.to_owned(), value.to_owned()))
                    .collect(),
                body: body.to_vec(),
            }),
            captured: None,
            error: None,
        }
    }

    #[test]
    fn gates_are_checked_in_order() {
        let mut service = HttpService::new(false, true, 0);
        assert_eq!(
            service
                .request_async(
                    0,
                    Context::Server,
                    &object(&[("Url", Value::str("https://example.com"))])
                )
                .expect_err("disabled")
                .to_string(),
            "HttpService: HTTP requests are not enabled."
        );
        let mut service = HttpService::new(true, false, 0);
        assert_eq!(
            service
                .request_async(
                    0,
                    Context::Server,
                    &object(&[("Url", Value::str("https://example.com"))])
                )
                .expect_err("host")
                .to_string(),
            "HttpService: HTTP requests are disabled by the host."
        );
        let mut service = HttpService::new(false, false, 0);
        assert_eq!(
            service
                .request_async(
                    0,
                    Context::Client,
                    &object(&[("Url", Value::str("https://example.com"))])
                )
                .expect_err("client")
                .to_string(),
            "HttpService: HTTP requests can only be made from the server"
        );
        assert_eq!(
            service
                .json_encode(&Value::Table(Table::new()))
                .expect("json"),
            "[]"
        );
        assert_eq!(service.generate_guid(false).len(), 36);
        assert_eq!(service.url_encode("a b"), "a%20b");
    }

    #[test]
    fn request_response_and_headers() {
        let mut service = HttpService::new(true, true, 0);
        service.set_transport(Some(Box::new(fake_response(
            200,
            b"ok",
            vec![("X-Test", "yes")],
        ))));
        let response = service
            .request_async(
                0,
                Context::Server,
                &object(&[("Url", Value::str("https://example.com"))]),
            )
            .expect("request");
        assert!(response.success);
        assert_eq!(response.status, 200);
        assert_eq!(response.body, b"ok");
        assert_eq!(
            response.headers.get("x-test").map(String::as_str),
            Some("yes")
        );
        assert_eq!(response.status_message, "OK");

        let mut service = HttpService::new(true, true, 0);
        service.set_transport(Some(Box::new(fake_response(404, b"missing", vec![]))));
        let response = service
            .request_async(
                0,
                Context::Server,
                &object(&[("Url", Value::str("https://example.com"))]),
            )
            .expect("request");
        assert!(!response.success);
        assert_eq!(response.status, 404);
        assert_eq!(response.body, b"missing");

        let body = service
            .get_async(0, Context::Server, "https://example.com", Vec::new())
            .expect("get");
        assert_eq!(body, b"missing");

        let fake = fake_response(200, b"{}", vec![]);
        let mut service = HttpService::new(true, true, 0);
        service.set_transport(Some(Box::new(fake)));
        service
            .post_async(
                0,
                Context::Server,
                "https://example.com",
                b"{}",
                "application/json",
                false,
                Vec::new(),
            )
            .expect("post");
    }

    #[test]
    fn captured_post_request() {
        let mut service = HttpService::new(true, true, 0);
        service.set_transport(Some(Box::new(fake_response(200, b"", vec![]))));
        service
            .post_async(
                0,
                Context::Server,
                "https://example.com",
                b"{}",
                "application/json",
                false,
                Vec::new(),
            )
            .expect("post");
        // The fake owns the captured request, so rebuild the same options and
        // inspect the validated shape directly.
        let mut options = HttpRequestOptions::post("https://example.com", b"{}".to_vec());
        options.set_header("content-type", "application/json");
        options.validate().expect("valid");
        let request = options.into_request().expect("request");
        assert_eq!(request.method, HttpMethod::Post);
        assert_eq!(request.body, b"{}");
        assert!(
            request
                .headers
                .iter()
                .any(|header| header.name == "content-type"
                    && header.value.expose() == "application/json")
        );
    }

    #[test]
    fn validation_errors_and_order() {
        let mut service = HttpService::new(true, true, 0);
        assert_eq!(
            service
                .request_async(0, Context::Server, &Value::Number(1.0))
                .expect_err("table")
                .to_string(),
            "HttpService: request options must be a table"
        );
        assert_eq!(
            service
                .request_async(
                    0,
                    Context::Server,
                    &object(&[
                        ("Url", Value::str("https://example.com")),
                        ("Method", Value::str("GET")),
                        ("Body", Value::str("x")),
                    ]),
                )
                .expect_err("body")
                .to_string(),
            "HttpService: Body is not allowed for GET or HEAD"
        );
        assert_eq!(
            service
                .request_async(
                    0,
                    Context::Server,
                    &object(&[
                        ("Url", Value::str("ftp://example.com")),
                        ("Method", Value::str("GET")),
                    ]),
                )
                .expect_err("scheme")
                .to_string(),
            "HttpService: URL scheme must be http or https"
        );
        assert_eq!(
            service
                .request_async(
                    0,
                    Context::Server,
                    &object(&[
                        ("Url", Value::str("https://example.com")),
                        ("Timeout", Value::Number(31.0)),
                    ]),
                )
                .expect_err("timeout")
                .to_string(),
            "HttpService: Timeout must be between 1 and 30"
        );
        assert_eq!(
            service
                .request_async(
                    0,
                    Context::Server,
                    &object(&[("Url", Value::str("http://example.com:22")),]),
                )
                .expect_err("port")
                .to_string(),
            "HttpService: URL is not allowed: http://example.com:22"
        );
        assert_eq!(
            service
                .request_async(
                    0,
                    Context::Server,
                    &object(&[("Url", Value::str("https://user@example.com"))]),
                )
                .expect_err("userinfo")
                .to_string(),
            "HttpService: URL is not allowed: https://user@example.com"
        );
        assert_eq!(
            service
                .request_async(
                    0,
                    Context::Server,
                    &object(&[
                        ("Url", Value::str("https://example.com")),
                        ("Method", Value::str("BREW"))
                    ]),
                )
                .expect_err("method")
                .to_string(),
            "HttpService: unsupported Method BREW"
        );
    }

    #[test]
    fn request_budget_is_500_per_minute() {
        let mut service = HttpService::new(true, true, 0);
        service.set_transport(Some(Box::new(fake_response(200, b"", vec![]))));
        for _ in 0..500 {
            service
                .get_async(0, Context::Server, "https://example.com", Vec::new())
                .expect("request");
        }
        assert_eq!(
            service
                .get_async(0, Context::Server, "https://example.com", Vec::new())
                .expect_err("budget")
                .to_string(),
            "HttpService: requests exceeded the limit of 500 requests per minute"
        );
        service
            .get_async(60_000, Context::Server, "https://example.com", Vec::new())
            .expect("refilled");
    }

    #[test]
    fn gzip_response_is_decompressed_and_head_has_no_body() {
        let compressed = gzip(b"hello");
        let mut response = TransportResponse {
            status: 200,
            status_message: String::new(),
            headers: vec![("Content-Encoding".to_owned(), "gzip".to_owned())],
            body: compressed,
        };
        let mut service = HttpService::new(true, true, 0);
        service.set_transport(Some(Box::new(Fake {
            response: Some(response.clone()),
            captured: None,
            error: None,
        })));
        let result = service
            .get_async(0, Context::Server, "https://example.com", Vec::new())
            .expect("gzip");
        assert_eq!(result, b"hello");

        response.headers.clear();
        response.body = b"body".to_vec();
        let mut service = HttpService::new(true, true, 0);
        service.set_transport(Some(Box::new(Fake {
            response: Some(response),
            captured: None,
            error: None,
        })));
        let mut options = HttpRequestOptions::get("https://example.com");
        options.method = HttpMethod::Head;
        options.validate().expect("valid");
        let result = service
            .request_validated(0, Context::Server, options)
            .expect("head");
        assert!(result.body.is_empty());
    }

    #[derive(Debug, Clone)]
    struct SharedFake {
        response: TransportResponse,
        captured: std::sync::Arc<std::sync::Mutex<Option<HttpRequest>>>,
    }

    impl HttpTransport for SharedFake {
        fn request(&mut self, request: &HttpRequest) -> Result<TransportResponse, String> {
            *self.captured.lock().expect("capture") = Some(request.clone());
            Ok(self.response.clone())
        }
    }

    #[test]
    fn post_content_type_and_redirect_response() {
        let captured = std::sync::Arc::new(std::sync::Mutex::new(None));
        let mut service = HttpService::new(true, true, 0);
        service.set_transport(Some(Box::new(SharedFake {
            response: TransportResponse {
                status: 200,
                status_message: String::new(),
                headers: Vec::new(),
                body: Vec::new(),
            },
            captured: captured.clone(),
        })));
        let body = service
            .post_async(
                0,
                Context::Server,
                "https://example.com",
                b"{}",
                "application/json",
                false,
                Vec::new(),
            )
            .expect("post");
        assert!(body.is_empty());
        let request = captured.lock().expect("capture").clone().expect("request");
        assert_eq!(request.method, HttpMethod::Post);
        assert_eq!(request.body, b"{}");
        assert!(request.headers.iter().any(|header| {
            header.name == "content-type" && header.value.expose() == "application/json"
        }));

        let captured = std::sync::Arc::new(std::sync::Mutex::new(None));
        let mut service = HttpService::new(true, true, 0);
        service.set_transport(Some(Box::new(SharedFake {
            response: TransportResponse {
                status: 302,
                status_message: String::new(),
                headers: vec![("Location".to_owned(), "https://example.com/next".to_owned())],
                body: Vec::new(),
            },
            captured: captured.clone(),
        })));
        let response = service
            .request_async(
                0,
                Context::Server,
                &object(&[("Url", Value::str("https://example.com"))]),
            )
            .expect("redirect");
        assert!(!response.success);
        assert_eq!(response.status, 302);
        assert_eq!(response.status_message, "Found");
        assert_eq!(
            response.headers.get("location").map(String::as_str),
            Some("https://example.com/next")
        );
    }

    #[test]
    fn host_gate_precedes_url_validation() {
        let mut service = HttpService::new(true, false, 0);
        assert_eq!(
            service
                .get_async(0, Context::Server, "https://example.com", Vec::new())
                .expect_err("host")
                .to_string(),
            "HttpService: HTTP requests are disabled by the host."
        );
    }

    #[test]
    fn json_and_url_helpers() {
        assert_eq!(url_encode(""), "");
        assert_eq!(url_encode("a b"), "a%20b");
        assert_eq!(url_encode("-_.~"), "-_.~");
        assert_eq!(url_encode("a+b&c=d"), "a%2Bb%26c%3Dd");
        assert_eq!(url_encode("é"), "%C3%A9");
        assert_eq!(
            url_encode("https://www.roblox.com/discover#/"),
            "https%3A%2F%2Fwww.roblox.com%2Fdiscover%23%2F"
        );
        assert_eq!(
            url_encode("Je suis allé au cinéma."),
            "Je%20suis%20all%C3%A9%20au%20cin%C3%A9ma."
        );
        let service = HttpService::new(false, false, 0);
        assert_eq!(
            service
                .json_encode(&Value::Table(Table::new()))
                .expect("json"),
            "[]"
        );
        assert_eq!(
            service
                .json_decode(b"[1,2,3]")
                .expect("decode")
                .as_table()
                .expect("table")
                .get_number(2.0),
            Some(&Value::Number(2.0))
        );
        assert_eq!(
            service
                .json_decode(b"[1,]")
                .expect_err("decode")
                .to_string(),
            "JSONDecode: invalid JSON at byte 4: unexpected token"
        );
    }
}
