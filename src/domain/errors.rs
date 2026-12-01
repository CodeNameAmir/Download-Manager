use crate::domain::download_state::DownloadState;
use thiserror::Error;

/// Errors arising from domain model validation and state transitions.
#[derive(Debug, Error)]
pub enum DomainError {
    /// Attempted an invalid download state transition.
    #[error("invalid state transition from {from} to {to}")]
    InvalidStateTransition {
        from: DownloadState,
        to: DownloadState,
    },

    /// The provided URL is malformed or uses an unsupported scheme.
    #[error("invalid URL: {0}")]
    InvalidUrl(String),

    /// The provided filename is empty, reserved, or contains invalid characters.
    #[error("invalid filename: {0}")]
    InvalidFilename(String),

    /// A path operation attempted to escape the target directory.
    #[error("path traversal detected: {0}")]
    PathTraversal(String),

    /// General domain validation failure.
    #[error("validation error: {0}")]
    ValidationError(String),
}

/// Errors arising from the HTTP download engine.
#[derive(Debug, Error)]
pub enum EngineError {
    /// Underlying HTTP client or transport error.
    #[error("HTTP error: {0}")]
    Http(#[from] reqwest::Error),

    /// Filesystem I/O error during download or assembly.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// Server does not support HTTP byte-range requests.
    #[error("server does not support byte-range requests")]
    RangeNotSupported,

    /// Remote resource changed between partial requests (ETag/Last-Modified mismatch).
    #[error("remote resource changed: {0}")]
    ResourceChanged(String),

    /// Download was cancelled by the user or system.
    #[error("download cancelled")]
    Cancelled,

    /// Download exceeded the configured maximum number of retries.
    #[error("maximum retries exceeded after {0} attempt(s)")]
    MaxRetriesExceeded(u32),

    /// Server returned an unexpected or invalid HTTP response.
    #[error("invalid server response: {0}")]
    InvalidResponse(String),
}

/// Errors arising from the persistence / SQLite storage layer.
#[derive(Debug, Error)]
pub enum PersistenceError {
    /// Underlying SQLite database error.
    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),

    /// Schema migration failure.
    #[error("migration error: {0}")]
    Migration(String),

    /// Requested record was not found in storage.
    #[error("record not found: {0}")]
    NotFound(String),

    /// Persisted record contained an invalid or unrecognized state.
    #[error("invalid persisted state: {0}")]
    InvalidState(String),
}
