//! The host web-API seam for the client application shell.
//!
//! The official app shell reaches Roblox's web APIs through engine-only
//! members (`HttpService:RequestInternal` and `HttpRbxApiService`). Those are
//! not place-script HTTP: they carry the client's own session and speak to
//! Roblox's public web endpoints. This trait lets the `player` app host supply
//! that transport without giving place scripts a socket.
//!
//! The host owns URL and host policy, credential attachment, request budgets
//! and timeouts. This module only defines the data shapes the script API sees.

use std::collections::BTreeMap;
use std::fmt;

/// One request the app shell's core scripts asked the host to make.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebRequest {
    /// HTTP method, uppercase (`GET`, `POST`, ...).
    pub method: String,
    /// Absolute `https` URL.
    pub url: String,
    /// Request headers in the order the script supplied them.
    pub headers: Vec<(String, String)>,
    /// Request body bytes.
    pub body: Vec<u8>,
}

impl WebRequest {
    /// Builds a `GET` request.
    pub fn get(url: impl Into<String>) -> Self {
        Self {
            method: "GET".to_owned(),
            url: url.into(),
            headers: Vec::new(),
            body: Vec::new(),
        }
    }
}

/// One response returned to the app shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebResponse {
    /// Whether the status is 2xx.
    pub success: bool,
    /// HTTP status code, `0` for a transport failure.
    pub status: u16,
    /// Reason phrase or transport failure message.
    pub status_message: String,
    /// Lowercase response headers to joined values.
    pub headers: BTreeMap<String, String>,
    /// Response body bytes.
    pub body: Vec<u8>,
}

impl WebResponse {
    /// A typed transport failure, with no status or body.
    pub fn failure(message: impl Into<String>) -> Self {
        Self {
            success: false,
            status: 0,
            status_message: message.into(),
            headers: BTreeMap::new(),
            body: Vec::new(),
        }
    }
}

/// The host transport behind the app shell's engine-only web members.
pub trait WebApi: fmt::Debug {
    /// Performs one request.
    ///
    /// A transport failure is a typed [`WebResponse::failure`], not an `Err`:
    /// the script layer turns both into the same `Success = false` response.
    fn request(&self, request: WebRequest) -> Result<WebResponse, String>;

    /// The user agent the app shell attaches to its requests.
    fn user_agent(&self) -> String;
}
