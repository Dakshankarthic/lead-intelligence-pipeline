use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub concurrency: usize,
    pub requests_per_second: u32,
    pub max_retries: u32,
    pub max_records_per_run: usize,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            concurrency: 4,
            requests_per_second: 5,
            max_retries: 3,
            max_records_per_run: 1000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ConfigError {
    #[error("{field} must be greater than zero")]
    MustBePositive { field: &'static str },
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
        assert_eq!(config.requests_per_second, 5);
        assert_eq!(config.max_retries, 3);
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
}
