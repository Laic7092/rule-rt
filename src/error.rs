use serde::ser::SerializeStruct;
use serde::{Deserialize, Serialize, Serializer};
use thiserror::Error;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Error)]
pub enum Error {
    #[error("operation cancelled")]
    Cancelled,

    #[error("operation timed out: {operation} after {after_ms} ms")]
    Timeout { operation: String, after_ms: u64 },

    #[error("host error: {0}")]
    Host(String),

    #[error("http error: {0}")]
    Http(String),

    #[error("url error: {0}")]
    Url(String),

    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("missing rule: {0}")]
    MissingRule(&'static str),

    #[error("unsupported rule `{rule}`: {reason}")]
    UnsupportedRule { rule: String, reason: String },

    #[error("invalid rule `{rule}`: {reason}")]
    InvalidRule { rule: String, reason: String },

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("js error: {0}")]
    Js(String),

    #[error("import error: {0}")]
    Import(String),
}

impl Error {
    /// Stable machine-readable code for FFI and protocol boundaries.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Cancelled => "cancelled",
            Self::Timeout { .. } => "timeout",
            Self::Host(_) => "host",
            Self::Http(_) => "http",
            Self::Url(_) => "url",
            Self::Json(_) => "json",
            Self::MissingRule(_) => "missing_rule",
            Self::UnsupportedRule { .. } => "unsupported_rule",
            Self::InvalidRule { .. } => "invalid_rule",
            Self::Io(_) => "io",
            Self::Js(_) => "js",
            Self::Import(_) => "import",
        }
    }

    pub fn is_cancelled(&self) -> bool {
        matches!(self, Self::Cancelled)
    }
}

/// Serializable error payload for host/FFI protocol boundaries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorInfo {
    pub code: String,
    pub message: String,
}

impl Serialize for Error {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let info = self.info();
        let mut state = serializer.serialize_struct("Error", 2)?;
        state.serialize_field("code", &info.code)?;
        state.serialize_field("message", &info.message)?;
        state.end()
    }
}

impl Error {
    pub fn info(&self) -> ErrorInfo {
        ErrorInfo {
            code: self.code().to_string(),
            message: self.to_string(),
        }
    }
}
