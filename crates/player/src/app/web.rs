//! The app shell's web transport.
//!
//! The official app shell reaches Roblox's public web APIs through engine-only
//! members. This module is the `player` implementation of
//! [`rbx_script::WebApi`]: it allows only `https` URLs on Roblox-owned hosts,
//! attaches the caller's `.ROBLOSECURITY` cookie (and nothing else) to those
//! hosts, bounds the response size, follows at most three redirects to allowed
//! hosts, and never prints a URL query, a header or a credential.
//!
//! Offline (`AppWeb::offline`) every request is a typed failure with status
//! zero, which is what the app's own error and empty states consume. No test
//! constructs the production transport.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt;
use std::io::Read;
use std::time::Duration;

use rbx_script::{WebApi, WebRequest, WebResponse};

use crate::engine::auth::SessionCredential;

/// The largest response body the app transport accepts.
pub const MAX_RESPONSE_BYTES: usize = 16 << 20;

/// The per-request whole-exchange timeout.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// The maximum redirects followed for one request.
const MAX_REDIRECTS: u8 = 3;

/// Hosts that are never sent the session credential even though they are
/// reachable by the app.
const CREDENTIAL_EXEMPT: [&str; 2] = ["setup.rbxcdn.com", "clientsettingscdn.roblox.com"];

/// The user agent the app shell attaches to its requests.
pub const APP_USER_AGENT: &str = concat!(
    "Roblox/WinInet rustblox/",
    env!("CARGO_PKG_VERSION"),
    " (+https://github.com/freegamerskids/rustblox)"
);

/// The app shell's HTTP transport.
pub struct AppWeb {
    credential: Option<SessionCredential>,
    agent: Option<ureq::Agent>,
    offline_identity: Option<AuthenticatedUser>,
    /// The latest CSRF token handed out by a 403 response for this session.
    csrf_token: RefCell<Option<String>>,
}

impl fmt::Debug for AppWeb {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AppWeb")
            .field("credential", &self.credential.is_some())
            .field("online", &self.agent.is_some())
            .finish()
    }
}

impl AppWeb {
    /// Builds the offline transport: every request is a typed failure.
    pub fn offline() -> Self {
        Self {
            credential: None,
            agent: None,
            offline_identity: None,
            csrf_token: RefCell::new(None),
        }
    }

    /// Builds the production transport with an optional web session.
    pub fn online(credential: Option<SessionCredential>) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout(REQUEST_TIMEOUT)
            .redirects(0)
            .build();
        Self {
            credential,
            agent: Some(agent),
            offline_identity: None,
            csrf_token: RefCell::new(None),
        }
    }

    /// Answers the user identity from the local app user when the web session
    /// did not authenticate.
    ///
    /// The app shell still talks to the public web for its feeds; those
    /// requests keep their own typed failures, which the app renders as its
    /// error and empty states.
    #[must_use]
    pub fn with_offline_identity(mut self, user: AuthenticatedUser) -> Self {
        if self.credential.is_some() {
            return self;
        }
        self.offline_identity = Some(user);
        self
    }

    /// The identity endpoint response for the local offline user.
    fn offline_identity_response(&self, url: &str) -> Option<WebResponse> {
        let user = self.offline_identity.as_ref()?;
        let path = url
            .strip_prefix("https://users.roblox.com")
            .or_else(|| url.strip_prefix("https://www.roblox.com"))?;
        if !path.starts_with("/v1/users/authenticated") {
            return None;
        }
        let body = serde_json::json!({
            "id": user.id,
            "name": user.name,
            "displayName": user.display_name,
            "created": "2020-01-01T00:00:00Z",
            "isPremium": false,
            "isUnder13": false,
            "isBanned": false,
            "hasVerifiedEmail": false,
            "isEmailVerified": false,
            "isPhoneVerified": false,
            "isAuthenticated": true,
            "countryCode": "US",
            "membershipType": "None",
            "accountAge": 1,
            "ageBracket": 0,
            "roles": [],
            "scopes": [],
            "isSubjectToChinaPolicies": false,
            "isEligibleForChina": false,
            "preferredLanguage": "en-us",
            "user": {
                "id": user.id,
                "name": user.name,
                "displayName": user.display_name,
            },
        });
        Some(WebResponse {
            success: true,
            status: 200,
            status_message: "OK".to_owned(),
            headers: BTreeMap::from([(
                "content-type".to_owned(),
                "application/json; charset=utf-8".to_owned(),
            )]),
            body: body.to_string().into_bytes(),
        })
    }

    /// Whether a session credential is attached to allowed hosts.
    pub fn has_credential(&self) -> bool {
        self.credential.is_some()
    }

    /// Fetches the authenticated user's profile, when a credential works.
    ///
    /// Returns `None` offline, without a credential, or when the endpoint
    /// rejects the session. The response body is not retained.
    pub fn authenticated_user(&self) -> Option<AuthenticatedUser> {
        if let Some(user) = &self.offline_identity {
            return Some(user.clone());
        }
        self.credential.as_ref()?;
        let response = self
            .request(WebRequest::get(
                "https://users.roblox.com/v1/users/authenticated",
            ))
            .ok()?;
        if !response.success {
            return None;
        }
        let value: serde_json::Value = serde_json::from_slice(&response.body).ok()?;
        let id = value.get("id")?.as_i64()?;
        let name = value.get("name")?.as_str()?.to_owned();
        let display_name = value
            .get("displayName")
            .and_then(serde_json::Value::as_str)
            .unwrap_or(&name)
            .to_owned();
        Some(AuthenticatedUser {
            id,
            name,
            display_name,
        })
    }

    /// Whether a web host may receive the session credential.
    fn may_receive_credential(host: &str) -> bool {
        is_roblox_host(host) && !CREDENTIAL_EXEMPT.contains(&host)
    }

    /// The headers this transport adds to one outgoing request.
    fn outgoing_headers(
        &self,
        method: &str,
        host: &str,
        request: &WebRequest,
    ) -> Vec<(String, String)> {
        let mut headers = vec![("User-Agent".to_owned(), APP_USER_AGENT.to_owned())];
        for (name, value) in &request.headers {
            if is_forbidden_header(name) {
                continue;
            }
            headers.push((name.clone(), value.clone()));
        }
        if let Some(credential) = &self.credential
            && AppWeb::may_receive_credential(host)
        {
            headers.push((
                "Cookie".to_owned(),
                format!(
                    ".ROBLOSECURITY={}",
                    String::from_utf8_lossy(credential.expose())
                ),
            ));
        }
        if is_mutating_method(method)
            && let Some(token) = self.csrf_token.borrow().as_ref()
        {
            headers.push(("X-CSRF-TOKEN".to_owned(), token.clone()));
        }
        headers
    }
}

/// The user the web session belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthenticatedUser {
    /// Account id.
    pub id: i64,
    /// Account username.
    pub name: String,
    /// Display name.
    pub display_name: String,
}

impl WebApi for AppWeb {
    fn request(&self, request: WebRequest) -> Result<WebResponse, String> {
        if let Some(response) = self.offline_identity_response(&request.url) {
            return Ok(response);
        }
        let Some(agent) = &self.agent else {
            return Ok(WebResponse::failure("the app is offline"));
        };
        let mut url = request.url.clone();
        let mut method = request.method.to_ascii_uppercase();
        let mut body = request.body.clone();
        let mut csrf_retried = false;
        for _ in 0..=MAX_REDIRECTS {
            let parsed = parse_url(&url)?;
            if !is_roblox_host(&parsed.host) {
                return Ok(WebResponse::failure(format!(
                    "{} is not a Roblox web host",
                    parsed.host
                )));
            }
            let headers = self.outgoing_headers(&method, &parsed.host, &request);
            let mut outgoing = agent.request(&method, &url);
            for (name, value) in &headers {
                outgoing = outgoing.set(name, value);
            }
            let response = if body.is_empty() {
                outgoing.call()
            } else {
                outgoing.send_bytes(&body)
            };
            let response = match response {
                Ok(response) => response,
                Err(ureq::Error::Status(status, response)) => {
                    if status == 403
                        && !csrf_retried
                        && let Some(token) = response.header("x-csrf-token")
                    {
                        *self.csrf_token.borrow_mut() = Some(token.to_owned());
                        csrf_retried = true;
                        continue;
                    }
                    return response_from_ureq(status, response, &method, &mut body);
                }
                Err(ureq::Error::Transport(error)) => {
                    return Ok(WebResponse::failure(error.to_string()));
                }
            };
            let status = response.status();
            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                let Some(location) = response.header("location") else {
                    return response_from_ureq(status, response, &method, &mut body);
                };
                let next = resolve_location(&url, location);
                if status == 303 || (status == 302 && method == "POST") {
                    method = "GET".to_owned();
                    body.clear();
                }
                url = next;
                continue;
            }
            return response_from_ureq(status, response, &method, &mut body);
        }
        Ok(WebResponse::failure("too many redirects"))
    }

    fn user_agent(&self) -> String {
        APP_USER_AGENT.to_owned()
    }
}

/// Reads a ureq response into the script-visible shape.
fn response_from_ureq(
    status: u16,
    response: ureq::Response,
    method: &str,
    _body: &mut Vec<u8>,
) -> Result<WebResponse, String> {
    let mut headers = BTreeMap::<String, String>::new();
    for name in response.headers_names() {
        if let Some(value) = response.header(&name) {
            headers
                .entry(name.to_ascii_lowercase())
                .and_modify(|existing| {
                    existing.push_str(", ");
                    existing.push_str(value);
                })
                .or_insert_with(|| value.to_owned());
        }
    }
    let status_text = response.status_text();
    let status_message = if status_text.is_empty() {
        format!("HTTP {status}")
    } else {
        status_text.to_owned()
    };
    let mut body = Vec::new();
    if method != "HEAD" {
        response
            .into_reader()
            .take((MAX_RESPONSE_BYTES + 1) as u64)
            .read_to_end(&mut body)
            .map_err(|error| error.to_string())?;
        if body.len() > MAX_RESPONSE_BYTES {
            return Ok(WebResponse::failure("the response body is too large"));
        }
    }
    Ok(WebResponse {
        success: (200..=299).contains(&status),
        status,
        status_message,
        headers,
        body,
    })
}

/// One absolute `https` URL without user info, a port or a fragment.
struct ParsedUrl {
    host: String,
}

/// Parses the scheme and host of an absolute URL.
fn parse_url(raw: &str) -> Result<ParsedUrl, String> {
    let Some(rest) = raw.strip_prefix("https://") else {
        return Err("only https URLs are allowed".to_owned());
    };
    let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..host_end];
    if authority.is_empty() || authority.contains('@') || authority.contains(':') {
        return Err("the URL authority is not a plain host".to_owned());
    }
    Ok(ParsedUrl {
        host: authority.to_ascii_lowercase(),
    })
}

/// Whether `host` belongs to Roblox's public web surface.
fn is_roblox_host(host: &str) -> bool {
    host == "roblox.com"
        || host.ends_with(".roblox.com")
        || host == "rbxcdn.com"
        || host.ends_with(".rbxcdn.com")
}

/// Whether a method changes server state and should carry the CSRF token.
fn is_mutating_method(method: &str) -> bool {
    !matches!(method, "GET" | "HEAD" | "OPTIONS")
}

/// Headers a script may not set on an app request.
fn is_forbidden_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "cookie" | "host" | "content-length" | "connection" | "transfer-encoding"
    )
}

/// Resolves a redirect target against the current absolute URL.
fn resolve_location(current: &str, location: &str) -> String {
    if location.starts_with("https://") {
        return location.to_owned();
    }
    let Some(rest) = current.strip_prefix("https://") else {
        return location.to_owned();
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if let Some(path) = location.strip_prefix("//") {
        return format!("https://{path}");
    }
    if location.starts_with('/') {
        return format!("https://{authority}{location}");
    }
    let base_path = &rest[authority_end..];
    let directory = match base_path.rfind('/') {
        Some(index) => &base_path[..=index],
        None => "/",
    };
    format!("https://{authority}{directory}{location}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_robtex_https_hosts_are_reachable() {
        assert!(is_roblox_host("games.roblox.com"));
        assert!(is_roblox_host("roblox.com"));
        assert!(is_roblox_host("tr.rbxcdn.com"));
        assert!(!is_roblox_host("roblox.com.evil.example"));
        assert!(!is_roblox_host("example.com"));
        assert!(parse_url("http://games.roblox.com/x").is_err());
        assert!(parse_url("https://user@games.roblox.com/x").is_err());
    }

    #[test]
    fn redirect_targets_stay_absolute() {
        assert_eq!(
            resolve_location("https://a.roblox.com/x/y", "/z"),
            "https://a.roblox.com/z"
        );
        assert_eq!(
            resolve_location("https://a.roblox.com/x/y", "z"),
            "https://a.roblox.com/x/z"
        );
        assert_eq!(
            resolve_location("https://a.roblox.com/x", "//b.roblox.com/q"),
            "https://b.roblox.com/q"
        );
    }

    #[test]
    fn the_csrf_token_is_cached_for_mutating_requests_only() {
        let web = AppWeb::online(None);
        let request = WebRequest::get("https://apis.roblox.com/v1/test");
        assert!(
            !web.outgoing_headers("GET", "apis.roblox.com", &request)
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case("x-csrf-token"))
        );
        *web.csrf_token.borrow_mut() = Some("csrf-test-token".to_owned());
        let headers = web.outgoing_headers("POST", "apis.roblox.com", &request);
        assert!(headers.iter().any(|(name, value)| {
            name.eq_ignore_ascii_case("x-csrf-token") && value == "csrf-test-token"
        }));
        assert!(!is_mutating_method("GET"));
        assert!(is_mutating_method("POST"));
        assert!(is_mutating_method("DELETE"));
    }

    #[test]
    fn script_headers_cannot_override_the_session() {
        assert!(is_forbidden_header("Cookie"));
        assert!(is_forbidden_header("host"));
        assert!(!is_forbidden_header("Content-Type"));
    }

    #[test]
    fn the_offline_transport_reports_a_typed_failure() {
        let web = AppWeb::offline();
        let response = web
            .request(WebRequest::get("https://www.roblox.com/"))
            .unwrap();
        assert!(!response.success);
        assert_eq!(response.status, 0);
        assert!(response.headers.is_empty());
        assert!(web.authenticated_user().is_none());
    }
}
