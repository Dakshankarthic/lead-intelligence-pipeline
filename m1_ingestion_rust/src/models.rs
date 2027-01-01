use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Canonical RawRecord matching `contracts/contracts.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RawRecord {
    pub record_id: String,
    pub source: String,
    pub raw_text: String,
    pub company_hint: Option<String>,
    pub address: Option<String>,
    pub content_hash: String,
    pub fetched_at: DateTime<Utc>,
}

/// Unnormalized inbound payload from a JSON/JSONL feed.
#[derive(Debug, Clone, Deserialize)]
pub struct InboundPayload {
    pub record_id: Option<String>,
    pub raw_text: Option<String>,
    pub company_hint: Option<String>,
    pub address: Option<String>,
}

/// Silent-failure alerts raised by the 7-day rolling drift detector.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DriftAlert {
    ZeroRecords {
        source: String,
    },
    VolumeDrop {
        source: String,
        current_count: usize,
        baseline_avg: f64,
        drop_pct: f64,
    },
    NullRateSpike {
        source: String,
        current_null_rate: f64,
        baseline_null_rate: f64,
    },
}

/// Structured JSON telemetry emitted at the end of every ingestion run.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunTelemetry {
    pub run_id: String,
    pub source: String,
    pub pulled: usize,
    pub inserted: usize,
    pub skipped_duplicates: usize,
    pub malformed: usize,
    pub null_rate: f64,
    pub drift_alerts: Vec<DriftAlert>,
    pub duration_ms: u128,
}
