//! Typed load and manifest errors with stable reason categories.

use std::fmt;

/// The category of a failed asset load.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LoadErrorKind {
    /// The content string failed canonicalisation.
    InvalidReference,
    /// The scheme is syntactically valid but unsupported.
    UnsupportedScheme,
    /// The target file does not exist.
    Missing,
    /// A file read failed.
    Io,
    /// The file or a decoded dimension exceeds the supported limit.
    TooLarge,
    /// The manifest `size` does not match the file.
    SizeMismatch,
    /// The manifest SHA-256 digest does not match the file.
    HashMismatch,
    /// The manifest kind differs from the consumer's expected kind.
    KindMismatch,
    /// The remote source required authentication (HTTP 401).
    Unauthorized,
    /// The remote source refused the request (HTTP 403).
    Forbidden,
    /// The remote source rate-limited the run (HTTP 429).
    RateLimited,
    /// The remote source failed with a server error (HTTP 5xx).
    ServerError,
    /// A transport, timeout or redirect failure.
    Network,
    /// The per-run network request budget is exhausted.
    BudgetExhausted,
    /// Fetching is disabled and no cache entry exists.
    FetchDisabled,
    /// The remote source returned an unexpected HTTP status.
    HttpStatus,
    /// The remote response used a content encoding rustblox cannot decode.
    UnsupportedEncoding,
    /// The bytes are not an accepted format for the kind.
    UnsupportedFormat,
    /// The bytes are an accepted format but are malformed.
    Decode,
}

impl LoadErrorKind {
    /// The stable reason category string.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InvalidReference => "invalid_reference",
            Self::UnsupportedScheme => "unsupported_scheme",
            Self::Missing => "missing",
            Self::Io => "io",
            Self::TooLarge => "too_large",
            Self::SizeMismatch => "size_mismatch",
            Self::HashMismatch => "hash_mismatch",
            Self::KindMismatch => "kind_mismatch",
            Self::Unauthorized => "unauthorized",
            Self::Forbidden => "forbidden",
            Self::RateLimited => "rate_limited",
            Self::ServerError => "server_error",
            Self::Network => "network",
            Self::BudgetExhausted => "budget_exhausted",
            Self::FetchDisabled => "fetch_disabled",
            Self::HttpStatus => "http_status",
            Self::UnsupportedEncoding => "unsupported_encoding",
            Self::UnsupportedFormat => "unsupported_format",
            Self::Decode => "decode",
        }
    }
}

impl fmt::Display for LoadErrorKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// A failed asset load with a category and a human-readable detail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadError {
    kind: LoadErrorKind,
    detail: String,
}

impl LoadError {
    /// Builds an error from a category and detail.
    pub fn new(kind: LoadErrorKind, detail: impl Into<String>) -> Self {
        Self {
            kind,
            detail: detail.into(),
        }
    }

    /// The failure category.
    pub fn kind(&self) -> LoadErrorKind {
        self.kind
    }

    /// The human-readable detail, for verbose logs and warnings.
    pub fn detail(&self) -> &str {
        &self.detail
    }
}

impl fmt::Display for LoadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.detail.is_empty() {
            formatter.write_str(self.kind.as_str())
        } else {
            write!(formatter, "{}: {}", self.kind.as_str(), self.detail)
        }
    }
}

impl std::error::Error for LoadError {}

/// A fatal `manifest.json` error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestError {
    message: String,
}

impl ManifestError {
    /// Builds a manifest error.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    /// The human-readable reason.
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for ManifestError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for ManifestError {}

/// A non-fatal manifest warning, such as an ignored entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestWarning {
    message: String,
}

impl ManifestWarning {
    /// Builds a warning.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }

    /// The human-readable warning text.
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl fmt::Display for ManifestWarning {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

pub(crate) fn invalid_reference(detail: impl Into<String>) -> LoadError {
    LoadError::new(LoadErrorKind::InvalidReference, detail)
}

pub(crate) fn missing(detail: impl Into<String>) -> LoadError {
    LoadError::new(LoadErrorKind::Missing, detail)
}

pub(crate) fn unsupported(detail: impl Into<String>) -> LoadError {
    LoadError::new(LoadErrorKind::UnsupportedFormat, detail)
}

pub(crate) fn decode(detail: impl Into<String>) -> LoadError {
    LoadError::new(LoadErrorKind::Decode, detail)
}

pub(crate) fn too_large(detail: impl Into<String>) -> LoadError {
    LoadError::new(LoadErrorKind::TooLarge, detail)
}
