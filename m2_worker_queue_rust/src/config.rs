use std::fmt;
use std::net::SocketAddr;

use thiserror::Error;

pub const DEFAULT_BIND_ADDR: &str = "127.0.0.1:8080";
pub const DEFAULT_DB_PATH: &str = "jobs.db";
pub const DEFAULT_HANDLER: &str = "http";
pub const DEFAULT_ALERT_WEBHOOK_FORMAT: &str = "slack";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandlerKind {
    Mock,
    Http,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebhookFormat {
    Slack,
    Json,
}

#[derive(Clone, PartialEq, Eq)]
pub struct AppSettings {
    pub bind_addr: SocketAddr,
    pub db_path: String,
    pub handler: HandlerKind,
    pub llm_service_url: Option<String>,
    pub alert_webhook_url: Option<String>,
    pub alert_webhook_format: WebhookFormat,
}

impl fmt::Debug for AppSettings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AppSettings")
            .field("bind_addr", &self.bind_addr)
            .field("db_path", &self.db_path)
            .field("handler", &self.handler)
            .field(
                "llm_service_url",
                &self.llm_service_url.as_ref().map(|_| "<redacted>"),
            )
            .field(
                "alert_webhook_url",
                &self.alert_webhook_url.as_ref().map(|_| "<redacted>"),
            )
            .field("alert_webhook_format", &self.alert_webhook_format)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SettingsError {
    #[error("invalid BIND_ADDR '{value}': expected host:port socket address")]
    InvalidBindAddr { value: String },

    #[error("DB_PATH must not be empty")]
    EmptyDbPath,

    #[error("HANDLER='{value}' is invalid; expected 'http' or 'mock'")]
    UnsupportedHandler { value: String },

    #[error("LLM_SERVICE_URL is required when HANDLER=http")]
    MissingLlmServiceUrl,

    #[error("LLM_SERVICE_URL must be a valid http:// or https:// URL")]
    InvalidLlmServiceUrl,

    #[error("ALERT_WEBHOOK_URL must be a valid http:// or https:// URL")]
    InvalidAlertWebhookUrl,

    #[error("ALERT_WEBHOOK_FORMAT='{value}' is invalid; expected 'slack' or 'json'")]
    InvalidAlertWebhookFormat { value: String },
}

impl AppSettings {
    pub fn from_env() -> Result<Self, SettingsError> {
        Self::from_lookup(|key| std::env::var(key).ok())
    }

    pub fn from_lookup<F>(lookup: F) -> Result<Self, SettingsError>
    where
        F: Fn(&str) -> Option<String>,
    {
        let bind_raw = lookup("BIND_ADDR").unwrap_or_else(|| DEFAULT_BIND_ADDR.to_string());
        let bind_addr = bind_raw
            .parse::<SocketAddr>()
            .map_err(|_| SettingsError::InvalidBindAddr { value: bind_raw })?;

        let db_path = lookup("DB_PATH").unwrap_or_else(|| DEFAULT_DB_PATH.to_string());
        if db_path.trim().is_empty() {
            return Err(SettingsError::EmptyDbPath);
        }

        let handler_raw = lookup("HANDLER").unwrap_or_else(|| DEFAULT_HANDLER.to_string());
        let handler = match handler_raw.as_str() {
            "mock" => HandlerKind::Mock,
            "http" => HandlerKind::Http,
            _ => {
                return Err(SettingsError::UnsupportedHandler { value: handler_raw });
            }
        };

        let llm_service_url = match handler {
            HandlerKind::Mock => None,
            HandlerKind::Http => {
                let raw = lookup("LLM_SERVICE_URL")
                    .map(|value| value.trim().to_string())
                    .filter(|value| !value.is_empty())
                    .ok_or(SettingsError::MissingLlmServiceUrl)?;
                if !is_valid_http_url(&raw) {
                    return Err(SettingsError::InvalidLlmServiceUrl);
                }
                Some(raw)
            }
        };

        let alert_webhook_url = match lookup("ALERT_WEBHOOK_URL") {
            Some(raw) => {
                let trimmed = raw.trim().to_string();
                if trimmed.is_empty() {
                    None
                } else if !is_valid_http_url(&trimmed) {
                    return Err(SettingsError::InvalidAlertWebhookUrl);
                } else {
                    Some(trimmed)
                }
            }
            None => None,
        };

        let format_raw = lookup("ALERT_WEBHOOK_FORMAT")
            .unwrap_or_else(|| DEFAULT_ALERT_WEBHOOK_FORMAT.to_string());
        let alert_webhook_format = match format_raw.as_str() {
            "slack" => WebhookFormat::Slack,
            "json" => WebhookFormat::Json,
            _ => {
                return Err(SettingsError::InvalidAlertWebhookFormat { value: format_raw });
            }
        };

        Ok(Self {
            bind_addr,
            db_path,
            handler,
            llm_service_url,
            alert_webhook_url,
            alert_webhook_format,
        })
    }
}

fn parse_env_usize<F>(lookup: &F, field: &'static str) -> Result<Option<usize>, ConfigError>
where
    F: Fn(&str) -> Option<String>,
{
    let Some(raw) = lookup(field) else {
        return Ok(None);
    };
    raw.trim()
        .parse::<usize>()
        .map(Some)
        .map_err(|_| ConfigError::InvalidEnvValue { field })
}

fn parse_env_u32<F>(lookup: &F, field: &'static str) -> Result<Option<u32>, ConfigError>
where
    F: Fn(&str) -> Option<String>,
{
    let Some(raw) = lookup(field) else {
        return Ok(None);
    };
    raw.trim()
        .parse::<u32>()
        .map(Some)
        .map_err(|_| ConfigError::InvalidEnvValue { field })
}

fn parse_env_u64<F>(lookup: &F, field: &'static str) -> Result<Option<u64>, ConfigError>
where
    F: Fn(&str) -> Option<String>,
{
    let Some(raw) = lookup(field) else {
        return Ok(None);
    };
    raw.trim()
        .parse::<u64>()
        .map(Some)
        .map_err(|_| ConfigError::InvalidEnvValue { field })
}

fn is_valid_http_url(raw: &str) -> bool {
    let has_scheme = raw.starts_with("http://") || raw.starts_with("https://");
    let has_host = raw
        .split_once("://")
        .map(|(_, rest)| !rest.is_empty() && !rest.starts_with('/'))
        .unwrap_or(false);
    has_scheme && has_host && !raw.chars().any(char::is_whitespace)
}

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

    #[error("invalid value for {field}: expected a valid integer")]
    InvalidEnvValue { field: &'static str },
}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(|key| std::env::var(key).ok())
    }

    pub fn from_lookup<F>(lookup: F) -> Result<Self, ConfigError>
    where
        F: Fn(&str) -> Option<String>,
    {
        let mut config = Self::default();
        if let Some(v) = parse_env_usize(&lookup, "CONCURRENCY")? {
            config.concurrency = v;
        }
        if let Some(v) = parse_env_u32(&lookup, "REQUESTS_PER_SECOND")? {
            config.requests_per_second = v;
        }
        if let Some(v) = parse_env_u32(&lookup, "BURST")? {
            config.burst = v;
        }
        if let Some(v) = parse_env_u32(&lookup, "MAX_RETRIES")? {
            config.max_retries = v;
        }
        if let Some(v) = parse_env_u64(&lookup, "REQUEST_TIMEOUT_MS")? {
            config.request_timeout_ms = v;
        }
        if let Some(v) = parse_env_u64(&lookup, "BACKOFF_BASE_MS")? {
            config.backoff_base_ms = v;
        }
        if let Some(v) = parse_env_u64(&lookup, "BACKOFF_MAX_MS")? {
            config.backoff_max_ms = v;
        }
        if let Some(v) = parse_env_usize(&lookup, "MAX_RECORDS_PER_RUN")? {
            config.max_records_per_run = v;
        }
        config.validate()?;
        Ok(config)
    }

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

    #[test]
    fn app_settings_requires_llm_url_for_http_and_redacts_in_debug() {
        let missing = AppSettings::from_lookup(|_| None);
        assert_eq!(missing, Err(SettingsError::MissingLlmServiceUrl));

        let invalid_url = AppSettings::from_lookup(|key| match key {
            "LLM_SERVICE_URL" => Some("ftp://secret.example.com/match".to_string()),
            _ => None,
        });
        assert_eq!(invalid_url, Err(SettingsError::InvalidLlmServiceUrl));
        assert!(
            !format!("{invalid_url:?}").contains("secret.example.com"),
            "error must not echo LLM_SERVICE_URL"
        );

        let valid = AppSettings::from_lookup(|key| match key {
            "LLM_SERVICE_URL" => Some("http://127.0.0.1:9000/match".to_string()),
            _ => None,
        });
        assert_eq!(
            valid,
            Ok(AppSettings {
                bind_addr: SocketAddr::from(([127, 0, 0, 1], 8080)),
                db_path: "jobs.db".to_string(),
                handler: HandlerKind::Http,
                llm_service_url: Some("http://127.0.0.1:9000/match".to_string()),
                alert_webhook_url: None,
                alert_webhook_format: WebhookFormat::Slack,
            })
        );
        assert!(!format!("{valid:?}").contains("127.0.0.1:9000"));

        let unknown = AppSettings::from_lookup(|key| {
            if key == "HANDLER" {
                Some("other".to_string())
            } else {
                None
            }
        });
        assert_eq!(
            unknown,
            Err(SettingsError::UnsupportedHandler {
                value: "other".to_string(),
            })
        );
    }

    #[test]
    fn app_settings_reads_defaults_and_overrides() {
        let defaults = AppSettings::from_lookup(|key| {
            if key == "HANDLER" {
                Some("mock".to_string())
            } else {
                None
            }
        });
        assert_eq!(
            defaults,
            Ok(AppSettings {
                bind_addr: SocketAddr::from(([127, 0, 0, 1], 8080)),
                db_path: "jobs.db".to_string(),
                handler: HandlerKind::Mock,
                llm_service_url: None,
                alert_webhook_url: None,
                alert_webhook_format: WebhookFormat::Slack,
            })
        );

        let overridden = AppSettings::from_lookup(|key| match key {
            "HANDLER" => Some("mock".to_string()),
            "BIND_ADDR" => Some("127.0.0.1:9090".to_string()),
            "DB_PATH" => Some("custom.db".to_string()),
            "ALERT_WEBHOOK_URL" => Some("https://hooks.example.test/secret-hook".to_string()),
            "ALERT_WEBHOOK_FORMAT" => Some("json".to_string()),
            _ => None,
        });
        assert_eq!(
            overridden,
            Ok(AppSettings {
                bind_addr: SocketAddr::from(([127, 0, 0, 1], 9090)),
                db_path: "custom.db".to_string(),
                handler: HandlerKind::Mock,
                llm_service_url: None,
                alert_webhook_url: Some("https://hooks.example.test/secret-hook".to_string()),
                alert_webhook_format: WebhookFormat::Json,
            })
        );
        assert!(!format!("{overridden:?}").contains("secret-hook"));

        let bad_webhook = AppSettings::from_lookup(|key| match key {
            "HANDLER" => Some("mock".to_string()),
            "ALERT_WEBHOOK_URL" => Some("ftp://hooks.example.test/secret".to_string()),
            _ => None,
        });
        assert_eq!(bad_webhook, Err(SettingsError::InvalidAlertWebhookUrl));
        assert!(!format!("{bad_webhook:?}").contains("hooks.example.test"));

        let bad_format = AppSettings::from_lookup(|key| match key {
            "HANDLER" => Some("mock".to_string()),
            "ALERT_WEBHOOK_FORMAT" => Some("xml".to_string()),
            _ => None,
        });
        assert_eq!(
            bad_format,
            Err(SettingsError::InvalidAlertWebhookFormat {
                value: "xml".to_string(),
            })
        );
    }

    #[test]
    fn config_from_lookup_overrides_and_validates() {
        let defaults = Config::from_lookup(|_| None);
        assert_eq!(defaults, Ok(Config::default()));

        let overridden = Config::from_lookup(|key| match key {
            "CONCURRENCY" => Some("2".to_string()),
            "REQUESTS_PER_SECOND" => Some("10".to_string()),
            "BURST" => Some("3".to_string()),
            "MAX_RETRIES" => Some("0".to_string()),
            "REQUEST_TIMEOUT_MS" => Some("5000".to_string()),
            "BACKOFF_BASE_MS" => Some("50".to_string()),
            "BACKOFF_MAX_MS" => Some("500".to_string()),
            "MAX_RECORDS_PER_RUN" => Some("25".to_string()),
            _ => None,
        });
        assert_eq!(
            overridden,
            Ok(Config {
                concurrency: 2,
                requests_per_second: 10,
                burst: 3,
                max_retries: 0,
                request_timeout_ms: 5000,
                backoff_base_ms: 50,
                backoff_max_ms: 500,
                max_records_per_run: 25,
            })
        );

        let bad_parse = Config::from_lookup(|key| {
            if key == "CONCURRENCY" {
                Some("abc".to_string())
            } else {
                None
            }
        });
        assert_eq!(
            bad_parse,
            Err(ConfigError::InvalidEnvValue {
                field: "CONCURRENCY",
            })
        );

        let bad_zero = Config::from_lookup(|key| {
            if key == "BURST" {
                Some("0".to_string())
            } else {
                None
            }
        });
        assert_eq!(
            bad_zero,
            Err(ConfigError::MustBePositive { field: "burst" })
        );
    }

    #[test]
    fn app_settings_rejects_invalid_bind_addr_and_empty_db_path() {
        let bad_addr = AppSettings::from_lookup(|key| match key {
            "HANDLER" => Some("mock".to_string()),
            "BIND_ADDR" => Some("not-a-socket".to_string()),
            _ => None,
        });
        assert_eq!(
            bad_addr,
            Err(SettingsError::InvalidBindAddr {
                value: "not-a-socket".to_string(),
            })
        );

        let empty_db = AppSettings::from_lookup(|key| match key {
            "HANDLER" => Some("mock".to_string()),
            "DB_PATH" => Some("   ".to_string()),
            _ => None,
        });
        assert_eq!(empty_db, Err(SettingsError::EmptyDbPath));
    }
}
