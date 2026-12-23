use thiserror::Error;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Error)]
pub enum Error {
    #[error("operation cancelled")]
    Cancelled,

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
