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

    #[error("permanent failure: {0}")]
    Permanent(String),
}

impl JobError {
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::RateLimited { .. } | Self::Timeout => true,
            Self::Server { status } => (500..=599).contains(status),
            Self::Permanent(_) => false,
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
}
