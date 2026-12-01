use std::io::ErrorKind;
use std::time::Duration;

use reqwest::StatusCode;

use crate::domain::EngineError;

const MAX_BACKOFF_MS: u64 = 30_000;

/// Retry configuration with exponential backoff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    pub max_retries: u32,
    pub base_backoff_ms: u64,
}

impl RetryPolicy {
    /// Creates a new `RetryPolicy`.
    pub fn new(max_retries: u32, base_backoff_ms: u64) -> Self {
        Self {
            max_retries,
            base_backoff_ms,
        }
    }

    /// Computes exponential backoff duration for `attempt` (0-indexed), capped at 30 seconds.
    pub fn backoff_duration(&self, attempt: u32) -> Duration {
        let shift = attempt.min(31);
        let multiplier = 1u64.checked_shl(shift).unwrap_or(u64::MAX);
        let millis = self
            .base_backoff_ms
            .saturating_mul(multiplier)
            .min(MAX_BACKOFF_MS);
        Duration::from_millis(millis)
    }
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_retries: 3,
            base_backoff_ms: 1000,
        }
    }
}

/// Returns `true` if `err` represents a transient failure worth retrying
/// (timeouts, connection resets, 5xx, 429, or 408), and `false` for
/// cancellation or non-retryable 4xx client errors (e.g., 404, 403, 401).
pub fn is_retryable(err: &EngineError) -> bool {
    match err {
        EngineError::Cancelled
        | EngineError::RangeNotSupported
        | EngineError::ResourceChanged(_)
        | EngineError::MaxRetriesExceeded(_) => false,

        EngineError::Io(io_err) => matches!(
            io_err.kind(),
            ErrorKind::TimedOut
                | ErrorKind::ConnectionReset
                | ErrorKind::ConnectionAborted
                | ErrorKind::BrokenPipe
                | ErrorKind::Interrupted
                | ErrorKind::WouldBlock
                | ErrorKind::UnexpectedEof
        ),

        EngineError::Http(req_err) => {
            if req_err.is_timeout() || req_err.is_connect() {
                return true;
            }
            if let Some(status) = req_err.status() {
                return is_retryable_status(status);
            }
            req_err.is_request() || req_err.is_body() || req_err.is_decode()
        }

        EngineError::InvalidResponse(msg) => {
            msg.starts_with("HTTP 5") || msg.starts_with("HTTP 429") || msg.starts_with("HTTP 408")
        }
    }
}

fn is_retryable_status(status: StatusCode) -> bool {
    status.is_server_error()
        || status == StatusCode::TOO_MANY_REQUESTS
        || status == StatusCode::REQUEST_TIMEOUT
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exponential_backoff_is_capped_at_30s() {
        let policy = RetryPolicy::new(10, 1000);
        assert_eq!(policy.backoff_duration(0), Duration::from_millis(1000));
        assert_eq!(policy.backoff_duration(1), Duration::from_millis(2000));
        assert_eq!(policy.backoff_duration(2), Duration::from_millis(4000));
        assert_eq!(policy.backoff_duration(3), Duration::from_millis(8000));
        assert_eq!(policy.backoff_duration(4), Duration::from_millis(16_000));
        assert_eq!(policy.backoff_duration(5), Duration::from_millis(30_000));
        assert_eq!(policy.backoff_duration(30), Duration::from_millis(30_000));
        assert_eq!(policy.backoff_duration(100), Duration::from_millis(30_000));
    }

    #[test]
    fn retryable_classification_for_domain_and_io_errors() {
        assert!(!is_retryable(&EngineError::Cancelled));
        assert!(!is_retryable(&EngineError::RangeNotSupported));
        assert!(!is_retryable(&EngineError::ResourceChanged(
            "etag changed".into()
        )));
        assert!(!is_retryable(&EngineError::MaxRetriesExceeded(3)));

        let reset = EngineError::Io(std::io::Error::new(
            ErrorKind::ConnectionReset,
            "reset by peer",
        ));
        assert!(is_retryable(&reset));

        let timed_out = EngineError::Io(std::io::Error::new(ErrorKind::TimedOut, "timed out"));
        assert!(is_retryable(&timed_out));

        let perm_denied = EngineError::Io(std::io::Error::new(
            ErrorKind::PermissionDenied,
            "permission denied",
        ));
        assert!(!is_retryable(&perm_denied));
    }

    #[test]
    fn retryable_classification_for_http_statuses() {
        assert!(is_retryable_status(StatusCode::INTERNAL_SERVER_ERROR));
        assert!(is_retryable_status(StatusCode::BAD_GATEWAY));
        assert!(is_retryable_status(StatusCode::SERVICE_UNAVAILABLE));
        assert!(is_retryable_status(StatusCode::TOO_MANY_REQUESTS));
        assert!(is_retryable_status(StatusCode::REQUEST_TIMEOUT));

        assert!(!is_retryable_status(StatusCode::NOT_FOUND));
        assert!(!is_retryable_status(StatusCode::FORBIDDEN));
        assert!(!is_retryable_status(StatusCode::UNAUTHORIZED));
        assert!(!is_retryable_status(StatusCode::BAD_REQUEST));

        assert!(is_retryable(&EngineError::InvalidResponse(
            "HTTP 503 Service Unavailable".into()
        )));
        assert!(is_retryable(&EngineError::InvalidResponse(
            "HTTP 429 Too Many Requests".into()
        )));
        assert!(!is_retryable(&EngineError::InvalidResponse(
            "HTTP 404 Not Found".into()
        )));
    }
}
