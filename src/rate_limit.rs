use std::sync::{Arc, Mutex};

use tokio::time::{Duration, Instant, sleep_until};

use crate::config::ConfigError;

#[derive(Debug, Clone)]
pub struct RateLimiter {
    inner: Arc<Inner>,
}

#[derive(Debug)]
struct Inner {
    interval: Duration,
    burst_offset: Duration,
    next_tat: Mutex<Instant>,
}

impl RateLimiter {
    pub fn new(requests_per_second: u32, burst: u32) -> Result<Self, ConfigError> {
        if requests_per_second == 0 {
            return Err(ConfigError::MustBePositive {
                field: "requests_per_second",
            });
        }
        if burst == 0 {
            return Err(ConfigError::MustBePositive { field: "burst" });
        }

        let interval_nanos = 1_000_000_000u64.div_ceil(u64::from(requests_per_second));
        let interval = Duration::from_nanos(interval_nanos);
        let burst_offset = interval.saturating_mul(burst.saturating_sub(1));

        Ok(Self {
            inner: Arc::new(Inner {
                interval,
                burst_offset,
                next_tat: Mutex::new(Instant::now()),
            }),
        })
    }

    pub async fn acquire(&self) {
        let wait_until = {
            let now = Instant::now();
            let mut next_tat = self
                .inner
                .next_tat
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());

            let base = (*next_tat).max(now);
            let allow_at = base.checked_sub(self.inner.burst_offset);
            let target = allow_at.filter(|&when| when > now);
            *next_tat = base.checked_add(self.inner.interval).unwrap_or(base);
            target
        };

        if let Some(target) = wait_until {
            sleep_until(target).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[tokio::test(start_paused = true)]
    async fn ten_requests_at_5_rps_burst_1_take_at_least_1800ms() -> TestResult {
        let start = Instant::now();
        let limiter = RateLimiter::new(5, 1)?;

        for _ in 0..10 {
            limiter.acquire().await;
        }

        assert!(start.elapsed() >= Duration::from_millis(1800));
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn burst_allows_immediate_requests_then_throttles() -> TestResult {
        let start = Instant::now();
        let limiter = RateLimiter::new(5, 3)?;

        for _ in 0..3 {
            limiter.acquire().await;
            assert_eq!(start.elapsed(), Duration::ZERO);
        }

        limiter.acquire().await;
        assert_eq!(start.elapsed(), Duration::from_millis(200));

        limiter.acquire().await;
        assert_eq!(start.elapsed(), Duration::from_millis(400));

        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn concurrent_tasks_stay_within_rate() -> TestResult {
        let start = Instant::now();
        let limiter = RateLimiter::new(5, 1)?;
        let total_tasks = 20usize;

        let mut handles = Vec::with_capacity(total_tasks);
        for _ in 0..total_tasks {
            let shared = limiter.clone();
            handles.push(tokio::spawn(async move {
                shared.acquire().await;
                Instant::now().duration_since(start)
            }));
        }

        let mut times = Vec::with_capacity(total_tasks);
        for handle in handles {
            times.push(handle.await?);
        }
        times.sort();

        assert_eq!(times.len(), total_tasks);
        if let Some(last) = times.last() {
            assert!(*last >= Duration::from_millis(3800));
        }

        for pair in times.windows(2) {
            assert!(pair[1].saturating_sub(pair[0]) >= Duration::from_millis(200));
        }

        // At 5 req/s with burst 1, the 6th request in any group must be >= 1s after the 1st.
        for window in times.windows(6) {
            assert!(window[5].saturating_sub(window[0]) >= Duration::from_secs(1));
        }

        Ok(())
    }

    #[test]
    fn invalid_rate_limiter_params_return_error() {
        assert!(matches!(
            RateLimiter::new(0, 1),
            Err(ConfigError::MustBePositive {
                field: "requests_per_second",
            })
        ));
        assert!(matches!(
            RateLimiter::new(5, 0),
            Err(ConfigError::MustBePositive { field: "burst" })
        ));
    }
}
