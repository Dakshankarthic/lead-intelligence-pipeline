use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub concurrency: usize,
    pub requests_per_second: u32,
    pub burst: u32,
    pub max_retries: u32,
    pub request_timeout_ms: u64,
    pub backoff_base_ms: u64,
    pub backoff_max_ms: u64,
    pub max_records_per_run: usize,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            concurrency: 4,
            requests_per_second: 1,
            burst: 1,
            max_retries: 2,
            request_timeout_ms: 60_000,
            backoff_base_ms: 1000,
            backoff_max_ms: 60_000,
            max_records_per_run: 1000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ConfigError {
    #[error("{field} must be greater than zero")]
    MustBePositive { field: &'static str },

    #[error("{max_field} must be greater than or equal to {min_field}")]
    InvalidRange {
        min_field: &'static str,
        max_field: &'static str,
    },
}

impl Config {
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.concurrency == 0 {
            return Err(ConfigError::MustBePositive {
                field: "concurrency",
            });
        }
        if self.requests_per_second == 0 {
            return Err(ConfigError::MustBePositive {
                field: "requests_per_second",
            });
        }
        if self.burst == 0 {
            return Err(ConfigError::MustBePositive { field: "burst" });
        }
        if self.request_timeout_ms == 0 {
            return Err(ConfigError::MustBePositive {
                field: "request_timeout_ms",
            });
        }
        if self.backoff_base_ms == 0 {
            return Err(ConfigError::MustBePositive {
                field: "backoff_base_ms",
            });
        }
        if self.backoff_max_ms == 0 {
            return Err(ConfigError::MustBePositive {
                field: "backoff_max_ms",
            });
        }
        if self.backoff_max_ms < self.backoff_base_ms {
            return Err(ConfigError::InvalidRange {
                min_field: "backoff_base_ms",
                max_field: "backoff_max_ms",
            });
        }
        if self.max_records_per_run == 0 {
            return Err(ConfigError::MustBePositive {
                field: "max_records_per_run",
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_values_are_valid() {
        let config = Config::default();
        assert_eq!(config.concurrency, 4);
        assert_eq!(config.requests_per_second, 1);
        assert_eq!(config.burst, 1);
        assert_eq!(config.max_retries, 2);
        assert_eq!(config.request_timeout_ms, 60_000);
        assert_eq!(config.backoff_base_ms, 1000);
        assert_eq!(config.backoff_max_ms, 60_000);
        assert_eq!(config.max_records_per_run, 1000);
        assert_eq!(config.validate(), Ok(()));
    }

    #[test]
    fn max_retries_zero_is_valid() {
        let config = Config {
            max_retries: 0,
            ..Config::default()
        };
        assert_eq!(config.validate(), Ok(()));
    }

    #[test]
    fn concurrency_zero_is_invalid() {
        let config = Config {
            concurrency: 0,
            ..Config::default()
        };
        assert_eq!(
            config.validate(),
            Err(ConfigError::MustBePositive {
                field: "concurrency",
            })
        );
    }

    #[test]
    fn requests_per_second_zero_is_invalid() {
        let config = Config {
            requests_per_second: 0,
            ..Config::default()
        };
        assert_eq!(
            config.validate(),
            Err(ConfigError::MustBePositive {
                field: "requests_per_second",
            })
        );
    }

    #[test]
    fn max_records_per_run_zero_is_invalid() {
        let config = Config {
            max_records_per_run: 0,
            ..Config::default()
        };
        assert_eq!(
            config.validate(),
            Err(ConfigError::MustBePositive {
                field: "max_records_per_run",
            })
        );
    }

    #[test]
    fn burst_zero_is_invalid() {
        let config = Config {
            burst: 0,
            ..Config::default()
        };
        assert_eq!(
            config.validate(),
            Err(ConfigError::MustBePositive { field: "burst" })
        );
    }

    #[test]
    fn request_timeout_ms_zero_is_invalid() {
        let config = Config {
            request_timeout_ms: 0,
            ..Config::default()
        };
        assert_eq!(
            config.validate(),
            Err(ConfigError::MustBePositive {
                field: "request_timeout_ms",
            })
        );
    }

    #[test]
    fn backoff_base_ms_zero_is_invalid() {
        let config = Config {
            backoff_base_ms: 0,
            ..Config::default()
        };
        assert_eq!(
            config.validate(),
            Err(ConfigError::MustBePositive {
                field: "backoff_base_ms",
            })
        );
    }

    #[test]
    fn backoff_max_ms_zero_is_invalid() {
        let config = Config {
            backoff_max_ms: 0,
            ..Config::default()
        };
        assert_eq!(
            config.validate(),
            Err(ConfigError::MustBePositive {
                field: "backoff_max_ms",
            })
        );
    }

    #[test]
    fn backoff_max_less_than_base_is_invalid() {
        let config = Config {
            backoff_base_ms: 5000,
            backoff_max_ms: 1000,
            ..Config::default()
        };
        assert_eq!(
            config.validate(),
            Err(ConfigError::InvalidRange {
                min_field: "backoff_base_ms",
                max_field: "backoff_max_ms",
            })
        );
    }

    #[test]
    fn backoff_max_equal_to_base_is_valid() {
        let config = Config {
            backoff_base_ms: 2000,
            backoff_max_ms: 2000,
            ..Config::default()
        };
        assert_eq!(config.validate(), Ok(()));
    }
}
