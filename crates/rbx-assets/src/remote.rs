//! The injectable remote transport: requests by asset id, responses with
//! bytes, status and content type.
//!
//! `rbx-assets` never opens a socket. The player installs an HTTP
//! implementation of [`RemoteSource`]; tests install a scripted fake. The
//! fetch policy and the on-disk cache live in [`crate::FetchManager`].

use std::fmt;

/// The largest body accepted from a remote source, 512 MiB.
pub const MAX_REMOTE_ASSET_BYTES: u64 = 512 * 1024 * 1024;

/// The transport's `Accept-Encoding` value.
///
/// The fetch manager decompresses a `gzip` response before sniffing, so the
/// transport must not decode it itself.
pub const ACCEPT_ENCODING: &str = "gzip";

/// One thumbnail request at the public thumbnails API.
///
/// The client resolves `rbxthumb://` references through this request rather
/// than the asset-delivery path: the thumbnail service maps the type and user
/// or asset id to an image URL at the requested size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThumbnailRequest {
    thumbnail_type: crate::uri::ThumbnailType,
    id: u64,
    width: u32,
    height: u32,
}

impl ThumbnailRequest {
    /// Builds a request for one thumbnail reference.
    pub fn new(
        thumbnail_type: crate::uri::ThumbnailType,
        id: u64,
        width: u32,
        height: u32,
    ) -> Self {
        Self {
            thumbnail_type,
            id,
            width,
            height,
        }
    }

    /// The thumbnail type.
    pub fn thumbnail_type(&self) -> crate::uri::ThumbnailType {
        self.thumbnail_type
    }

    /// The user or asset id, in decimal.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// The requested width in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// The requested height in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The `size` query value, `<width>x<height>`.
    pub fn size(&self) -> String {
        format!("{}x{}", self.width, self.height)
    }
}

/// One asset-delivery request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteRequest {
    asset_id: u64,
    if_none_match: Option<String>,
    user_agent: String,
    thumbnail: Option<ThumbnailRequest>,
}

impl RemoteRequest {
    /// Builds a request for `asset_id`.
    pub fn new(
        asset_id: u64,
        if_none_match: Option<String>,
        user_agent: impl Into<String>,
    ) -> Self {
        Self {
            asset_id,
            if_none_match,
            user_agent: user_agent.into(),
            thumbnail: None,
        }
    }

    /// Marks this request as a thumbnail fetch.
    #[must_use]
    pub fn with_thumbnail(mut self, thumbnail: ThumbnailRequest) -> Self {
        self.thumbnail = Some(thumbnail);
        self
    }

    /// The thumbnail requested by this call, if any.
    ///
    /// When set, the transport must resolve it through the thumbnails API
    /// rather than the asset-delivery endpoint the id names.
    pub fn thumbnail(&self) -> Option<&ThumbnailRequest> {
        self.thumbnail.as_ref()
    }

    /// The decimal asset id to fetch.
    pub fn asset_id(&self) -> u64 {
        self.asset_id
    }

    /// The `If-None-Match` value for a stale cache entry, when one is known.
    pub fn if_none_match(&self) -> Option<&str> {
        self.if_none_match.as_deref()
    }

    /// The `User-Agent` the transport must send.
    pub fn user_agent(&self) -> &str {
        &self.user_agent
    }
}

/// The HTTP status of a remote response, without exposing an HTTP crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RemoteStatus {
    /// `200 OK`: the body is the asset.
    Ok,
    /// `304 Not Modified`: the cached body is still current.
    NotModified,
    /// `401 Unauthorized`.
    Unauthorized,
    /// `403 Forbidden`.
    Forbidden,
    /// `404 Not Found`.
    NotFound,
    /// `429 Too Many Requests`.
    RateLimited,
    /// Any `5xx` server error.
    ServerError(u16),
    /// Any other status.
    Other(u16),
}

impl RemoteStatus {
    /// Maps an HTTP status code to its category.
    pub fn from_code(code: u16) -> Self {
        match code {
            200 => Self::Ok,
            304 => Self::NotModified,
            401 => Self::Unauthorized,
            403 => Self::Forbidden,
            404 => Self::NotFound,
            429 => Self::RateLimited,
            500..=599 => Self::ServerError(code),
            other => Self::Other(other),
        }
    }

    /// The numeric HTTP status code.
    pub fn code(self) -> u16 {
        match self {
            Self::Ok => 200,
            Self::NotModified => 304,
            Self::Unauthorized => 401,
            Self::Forbidden => 403,
            Self::NotFound => 404,
            Self::RateLimited => 429,
            Self::ServerError(code) | Self::Other(code) => code,
        }
    }

    /// Whether the fetch policy retries this status.
    pub fn is_retryable(self) -> bool {
        matches!(self, Self::RateLimited | Self::ServerError(_))
    }

    /// A short human-readable label.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::NotModified => "not_modified",
            Self::Unauthorized => "unauthorized",
            Self::Forbidden => "forbidden",
            Self::NotFound => "not_found",
            Self::RateLimited => "rate_limited",
            Self::ServerError(_) => "server_error",
            Self::Other(_) => "other",
        }
    }
}

impl fmt::Display for RemoteStatus {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "HTTP {} ({})", self.code(), self.as_str())
    }
}

/// A remote response, successful or not.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RemoteResponse {
    /// The HTTP status category.
    pub status: RemoteStatus,
    /// The body bytes exactly as received on the wire.
    ///
    /// When `content_encoding` is `gzip`, these are compressed; the fetch
    /// manager decompresses them before sniffing and caching.
    pub bytes: Vec<u8>,
    /// The `Content-Type` header, when the server sent one.
    pub content_type: Option<String>,
    /// The `Content-Encoding` header, when the server sent one.
    pub content_encoding: Option<String>,
    /// The `ETag` header, when the server sent one.
    pub etag: Option<String>,
}

impl Default for RemoteStatus {
    fn default() -> Self {
        Self::Other(0)
    }
}

impl RemoteResponse {
    /// Builds a response with an explicit status and body.
    pub fn new(status: RemoteStatus, bytes: Vec<u8>) -> Self {
        Self {
            status,
            bytes,
            content_type: None,
            content_encoding: None,
            etag: None,
        }
    }

    /// Builds a successful response with a content type.
    pub fn ok(bytes: Vec<u8>, content_type: impl Into<String>) -> Self {
        Self::new(RemoteStatus::Ok, bytes).with_content_type(content_type)
    }

    /// Builds a bodyless response with an explicit status.
    pub fn status(status: RemoteStatus) -> Self {
        Self::new(status, Vec::new())
    }

    /// Sets the content type.
    pub fn with_content_type(mut self, content_type: impl Into<String>) -> Self {
        self.content_type = Some(content_type.into());
        self
    }

    /// Sets the wire content encoding.
    pub fn with_content_encoding(mut self, content_encoding: impl Into<String>) -> Self {
        self.content_encoding = Some(content_encoding.into());
        self
    }

    /// Sets the ETag.
    pub fn with_etag(mut self, etag: impl Into<String>) -> Self {
        self.etag = Some(etag.into());
        self
    }
}

/// Why a transport could not produce a response.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RemoteErrorKind {
    /// The request timed out.
    Timeout,
    /// A DNS, TLS, connection or body-read failure.
    Transport,
    /// A redirect pointed outside the allowed CDN hosts, or used a non-HTTPS
    /// scheme.
    RedirectRefused,
    /// More than the allowed number of redirects were followed.
    TooManyRedirects,
    /// The body exceeded the configured limit.
    TooLarge,
}

impl RemoteErrorKind {
    /// The stable reason string.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Timeout => "timeout",
            Self::Transport => "transport",
            Self::RedirectRefused => "redirect_refused",
            Self::TooManyRedirects => "too_many_redirects",
            Self::TooLarge => "too_large",
        }
    }

    /// Whether the fetch policy retries this failure.
    pub fn is_retryable(self) -> bool {
        matches!(self, Self::Timeout | Self::Transport)
    }
}

impl fmt::Display for RemoteErrorKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// A transport failure with a category and detail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteError {
    kind: RemoteErrorKind,
    detail: String,
}

impl RemoteError {
    /// Builds a transport failure.
    pub fn new(kind: RemoteErrorKind, detail: impl Into<String>) -> Self {
        Self {
            kind,
            detail: detail.into(),
        }
    }

    /// The failure category.
    pub fn kind(&self) -> RemoteErrorKind {
        self.kind
    }

    /// The human-readable detail.
    pub fn detail(&self) -> &str {
        &self.detail
    }

    /// Whether the fetch policy retries this failure.
    pub fn is_retryable(&self) -> bool {
        self.kind.is_retryable()
    }
}

impl fmt::Display for RemoteError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.detail.is_empty() {
            formatter.write_str(self.kind.as_str())
        } else {
            write!(formatter, "{}: {}", self.kind.as_str(), self.detail)
        }
    }
}

impl std::error::Error for RemoteError {}

/// An injectable asset-delivery transport.
///
/// Implementations perform the actual I/O; they must not add authentication
/// or follow a redirect off the allowed CDN hosts.
pub trait RemoteSource: fmt::Debug {
    /// Fetches one asset.
    fn fetch(&self, request: &RemoteRequest) -> Result<RemoteResponse, RemoteError>;

    /// Fetches one thumbnail image.
    ///
    /// The default refuses, so a transport that only speaks the
    /// asset-delivery endpoint keeps working; the player's HTTP transport
    /// resolves the public thumbnails API. A `fetch` that receives a request
    /// with [`RemoteRequest::thumbnail`] set must delegate here.
    fn fetch_thumbnail(&self, request: &ThumbnailRequest) -> Result<RemoteResponse, RemoteError> {
        Err(RemoteError::new(
            RemoteErrorKind::Transport,
            format!(
                "thumbnail transport is not installed for {} {}x{}",
                request.id, request.width, request.height
            ),
        ))
    }
}
