use std::time::Duration;

use crate::config::Config;
use crate::error::JobError;

const MAX_JITTER_FRACTION: f64 = 0.25;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RetryDecision {
    Retry(Duration),
    Fail(String),
}

pub fn decide_retry(
    error: &JobError,
    attempts: u32,
    config: &Config,
    random_unit: f64,
) -> RetryDecision {
    if !error.is_retryable() {
        return RetryDecision::Fail(error.code());
    }

    if attempts > config.max_retries {
        return RetryDecision::Fail(format!("max_retries_exhausted:{}", error.code()));
    }

    let exponent = attempts.saturating_sub(1);
    let shift = exponent.min(127);
    let base_ms = u128::from(config.backoff_base_ms);
    let max_ms = u128::from(config.backoff_max_ms);
    let raw_ms = base_ms.saturating_mul(1u128 << shift);

    let capped_ms = if raw_ms >= max_ms {
        max_ms
    } else {
        let clamped_random = if random_unit.is_finite() {
            random_unit.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let jitter_ms = (raw_ms as f64 * MAX_JITTER_FRACTION * clamped_random).floor() as u128;
        raw_ms.saturating_add(jitter_ms).min(max_ms)
    };

    let mut delay = Duration::from_millis(u64::try_from(capped_ms).unwrap_or(u64::MAX));
    if let JobError::RateLimited {
        retry_after: Some(retry_after),
    } = error
    {
        delay = delay.max(*retry_after);
    }

    RetryDecision::Retry(delay)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delays_double_and_cap() {
        let config = Config {
            max_retries: 10,
            ..Config::default()
        };
        let expected_ms = [
            1_000, 2_000, 4_000, 8_000, 16_000, 32_000, 60_000, 60_000, 60_000, 60_000,
        ];

        for (idx, ms) in expected_ms.iter().enumerate() {
            let attempts = (idx + 1) as u32;
            assert_eq!(
                decide_retry(&JobError::Timeout, attempts, &config, 0.0),
                RetryDecision::Retry(Duration::from_millis(*ms)),
                "unexpected delay for attempts={attempts}"
            );
        }
    }

    #[test]
    fn jitter_stays_in_0_to_25_percent_range() {
        let config = Config {
            max_retries: 10,
            ..Config::default()
        };

        assert_eq!(
            decide_retry(&JobError::Timeout, 1, &config, 0.0),
            RetryDecision::Retry(Duration::from_millis(1_000))
        );
        assert_eq!(
            decide_retry(&JobError::Timeout, 1, &config, 0.5),
            RetryDecision::Retry(Duration::from_millis(1_125))
        );
        assert_eq!(
            decide_retry(&JobError::Timeout, 1, &config, 1.0),
            RetryDecision::Retry(Duration::from_millis(1_250))
        );

        // Out-of-range and non-finite random values stay clamped within [0%, 25%].
        assert_eq!(
            decide_retry(&JobError::Timeout, 1, &config, -1.0),
            RetryDecision::Retry(Duration::from_millis(1_000))
        );
        assert_eq!(
            decide_retry(&JobError::Timeout, 1, &config, 2.0),
            RetryDecision::Retry(Duration::from_millis(1_250))
        );
        assert_eq!(
            decide_retry(&JobError::Timeout, 1, &config, f64::NAN),
            RetryDecision::Retry(Duration::from_millis(1_000))
        );

        // Floor keeps jitter <= 25% even when 25% is fractional (10 * 0.25 = 2.5 -> 2).
        let small_base = Config {
            backoff_base_ms: 10,
            ..config.clone()
        };
        assert_eq!(
            decide_retry(&JobError::Timeout, 1, &small_base, 1.0),
            RetryDecision::Retry(Duration::from_millis(12))
        );

        // Jitter cannot push the computed backoff past backoff_max_ms.
        assert_eq!(
            decide_retry(&JobError::Timeout, 7, &config, 1.0),
            RetryDecision::Retry(Duration::from_millis(60_000))
        );
    }

    #[test]
    fn retry_after_is_respected_even_above_cap() {
        let config = Config {
            max_retries: 3,
            ..Config::default()
        };

        let above_cap = JobError::RateLimited {
            retry_after: Some(Duration::from_secs(120)),
        };
        assert_eq!(
            decide_retry(&above_cap, 1, &config, 0.0),
            RetryDecision::Retry(Duration::from_secs(120))
        );

        let below_backoff = JobError::RateLimited {
            retry_after: Some(Duration::from_millis(500)),
        };
        assert_eq!(
            decide_retry(&below_backoff, 3, &config, 0.0),
            RetryDecision::Retry(Duration::from_secs(4))
        );
    }

    #[test]
    fn permanent_and_non_5xx_errors_never_retry() {
        let config = Config::default();

        assert_eq!(
            decide_retry(
                &JobError::Permanent("bad input".to_string()),
                1,
                &config,
                0.0
            ),
            RetryDecision::Fail("permanent_error".to_string())
        );
        assert_eq!(
            decide_retry(&JobError::Server { status: 400 }, 1, &config, 0.0),
            RetryDecision::Fail("http_400".to_string())
        );
        assert_eq!(
            decide_retry(&JobError::Server { status: 404 }, 1, &config, 0.0),
            RetryDecision::Fail("http_404".to_string())
        );
    }

    #[test]
    fn retries_stop_at_max_retries() {
        let config = Config {
            max_retries: 3,
            ..Config::default()
        };

        assert!(matches!(
            decide_retry(&JobError::Server { status: 503 }, 3, &config, 0.0),
            RetryDecision::Retry(_)
        ));
        assert!(matches!(
            decide_retry(&JobError::Server { status: 503 }, 4, &config, 0.0),
            RetryDecision::Fail(_)
        ));

        let no_retries = Config {
            max_retries: 0,
            ..Config::default()
        };
        assert!(matches!(
            decide_retry(&JobError::Timeout, 1, &no_retries, 0.0),
            RetryDecision::Fail(_)
        ));
    }

    #[test]
    fn large_attempt_numbers_do_not_overflow_or_panic() {
        let config = Config {
            max_retries: u32::MAX,
            ..Config::default()
        };

        assert_eq!(
            decide_retry(&JobError::Timeout, 0, &config, 0.0),
            RetryDecision::Retry(Duration::from_millis(1_000))
        );
        for attempts in [64, 128, 1_000, u32::MAX] {
            assert_eq!(
                decide_retry(&JobError::Timeout, attempts, &config, 1.0),
                RetryDecision::Retry(Duration::from_millis(60_000)),
                "unexpected result for attempts={attempts}"
            );
        }
    }
}
