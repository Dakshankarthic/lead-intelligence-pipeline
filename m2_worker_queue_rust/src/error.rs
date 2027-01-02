use std::time::Duration;

use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum JobError {
    #[error("rate limited (retry after {retry_after:?})")]
    RateLimited { retry_after: Option<Duration> },

    #[error("server error (status {status})")]
    Server { status: u16 },

    #[error("request timed out")]
    Timeout,

    #[error("connection error: {code}")]
    Connection { code: &'static str },

    #[error("invalid response")]
    InvalidResponse,

    #[error("permanent failure: {0}")]
    Permanent(String),
}

impl JobError {
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::RateLimited { .. } | Self::Timeout | Self::Connection { .. } => true,
            Self::Server { status } => (500..=599).contains(status),
            Self::InvalidResponse | Self::Permanent(_) => false,
        }
    }

    /// Returns a short, privacy-safe error code suitable for logs and `last_error`.
    pub fn code(&self) -> String {
        match self {
            Self::RateLimited { .. } => "http_429".to_string(),
            Self::Server { status } => format!("http_{status}"),
            Self::Timeout => "timeout".to_string(),
            Self::Connection { code } => (*code).to_string(),
            Self::InvalidResponse => "invalid_response".to_string(),
            Self::Permanent(_) => "permanent_error".to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limited_is_retryable() {
        assert!(JobError::RateLimited { retry_after: None }.is_retryable());
        assert!(
            JobError::RateLimited {
                retry_after: Some(Duration::from_secs(5)),
            }
            .is_retryable()
        );
    }

    #[test]
    fn timeout_is_retryable() {
        assert!(JobError::Timeout.is_retryable());
    }

    #[test]
    fn server_5xx_is_retryable() {
        for status in [500, 502, 503, 599] {
            assert!(
                JobError::Server { status }.is_retryable(),
                "expected status {status} to be retryable"
            );
        }
    }

    #[test]
    fn server_non_5xx_is_not_retryable() {
        for status in [200, 400, 404, 499, 600] {
            assert!(
                !JobError::Server { status }.is_retryable(),
                "expected status {status} not to be retryable"
            );
        }
    }

    #[test]
    fn permanent_is_not_retryable() {
        assert!(!JobError::Permanent("bad input".to_string()).is_retryable());
    }

    #[test]
    fn error_codes_are_short_and_privacy_safe() {
        assert_eq!(
            JobError::RateLimited { retry_after: None }.code(),
            "http_429"
        );
        assert_eq!(JobError::Server { status: 503 }.code(), "http_503");
        assert_eq!(JobError::Timeout.code(), "timeout");
        assert!(
            JobError::Connection {
                code: "connection_refused"
            }
            .is_retryable()
        );
        assert_eq!(
            JobError::Connection {
                code: "connection_refused"
            }
            .code(),
            "connection_refused"
        );
        assert!(!JobError::InvalidResponse.is_retryable());
        assert_eq!(JobError::InvalidResponse.code(), "invalid_response");
        assert_eq!(
            JobError::Permanent("secret-payload".to_string()).code(),
            "permanent_error"
        );
    }
}
