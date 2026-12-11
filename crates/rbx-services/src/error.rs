//! Typed service errors with the canonical `<code>: <message>` rendering.
//!
//! Scripts compare and log the rendered strings, so [`ServiceError`] stores
//! exactly the documented prefix and message. Numeric prefixes are the public
//! DataStore error codes; symbolic prefixes are the published error names.

use std::fmt;

/// The prefix of a rendered service error.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ErrorPrefix {
    /// A decimal DataStore error code.
    Numeric(u16),
    /// A published symbolic error name.
    Symbolic(String),
}

impl fmt::Display for ErrorPrefix {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Numeric(code) => write!(formatter, "{code}"),
            Self::Symbolic(name) => formatter.write_str(name),
        }
    }
}

/// One service failure, rendered as `<prefix>: <message>`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ServiceError {
    prefix: ErrorPrefix,
    message: String,
}

impl ServiceError {
    /// Builds an error with a decimal code.
    pub fn numeric(code: u16, message: impl Into<String>) -> Self {
        Self {
            prefix: ErrorPrefix::Numeric(code),
            message: message.into(),
        }
    }

    /// Builds an error with a symbolic name.
    pub fn symbolic(name: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            prefix: ErrorPrefix::Symbolic(name.into()),
            message: message.into(),
        }
    }

    /// The numeric code, if this error has one.
    pub fn code(&self) -> Option<u16> {
        match &self.prefix {
            ErrorPrefix::Numeric(code) => Some(*code),
            ErrorPrefix::Symbolic(_) => None,
        }
    }

    /// The symbolic name, if this error has one.
    pub fn symbol(&self) -> Option<&str> {
        match &self.prefix {
            ErrorPrefix::Numeric(_) => None,
            ErrorPrefix::Symbolic(name) => Some(name),
        }
    }

    /// The message after the prefix.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Replaces the message while keeping the prefix.
    pub fn with_message(self, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            ..self
        }
    }

    /// The canonical internal-backend corruption error.
    pub fn corrupt_backend() -> Self {
        Self::symbolic(
            "InternalServerError",
            "the local service backend is corrupted",
        )
    }

    /// The generic internal server error.
    pub fn internal() -> Self {
        Self::symbolic("InternalServerError", "An internal server error occurred.")
    }

    /// A DataStore shutdown error (401).
    pub fn shutting_down() -> Self {
        Self::numeric(
            401,
            "Request failed. DataModel is inaccessible while the experience is shutting down.",
        )
    }
}

impl fmt::Display for ServiceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.prefix, self.message)
    }
}

impl std::error::Error for ServiceError {}

impl From<std::io::Error> for ServiceError {
    fn from(error: std::io::Error) -> Self {
        Self::symbolic("InternalServerError", error.to_string())
    }
}
