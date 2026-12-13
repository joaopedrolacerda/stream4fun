use thiserror::Error;

/// Unified error type for `stream4fun-core`.
#[derive(Debug, Error)]
pub enum CoreError {
    #[error("invalid URL: {0}")]
    InvalidUrl(String),

    #[error("HTTP request failed: {0}")]
    Http(#[from] reqwest::Error),

    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),

    #[error("resource not found: {0}")]
    NotFound(String),

    #[error("download error: {0}")]
    Download(String),

    #[error("cast error: {0}")]
    Cast(String),
}

pub type CoreResult<T> = Result<T, CoreError>;
