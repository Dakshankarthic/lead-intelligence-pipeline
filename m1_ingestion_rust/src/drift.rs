use crate::models::{DriftAlert, RawRecord};
use crate::storage::BaselineStats;

/// Computes the fraction of records missing either `company_hint` or `address`.
pub fn compute_null_rate(records: &[RawRecord]) -> f64 {
    if records.is_empty() {
        return 0.0;
    }
    let missing = records
        .iter()
        .filter(|r| r.company_hint.is_none() || r.address.is_none())
        .count();
    missing as f64 / records.len() as f64
}

/// Evaluates silent upstream drift against a rolling 7-day baseline.
pub fn evaluate_drift(
    source: &str,
    pulled: usize,
    null_rate: f64,
    baseline: BaselineStats,
) -> Vec<DriftAlert> {
    let mut alerts = Vec::new();

    if pulled == 0 {
        alerts.push(DriftAlert::ZeroRecords {
            source: source.to_string(),
        });
        return alerts;
    }

    if baseline.prior_runs > 0 && baseline.avg_pulled > 0.0 {
        let ratio = pulled as f64 / baseline.avg_pulled;
        if ratio < 0.50 {
            alerts.push(DriftAlert::VolumeDrop {
                source: source.to_string(),
                current_count: pulled,
                baseline_avg: baseline.avg_pulled,
                drop_pct: (1.0 - ratio) * 100.0,
            });
        }
    }

    let spike_threshold = if baseline.prior_runs > 0 {
        (baseline.avg_null_rate + 0.25).min(0.95)
    } else {
        0.50
    };

    if null_rate > spike_threshold {
        alerts.push(DriftAlert::NullRateSpike {
            source: source.to_string(),
            current_null_rate: null_rate,
            baseline_null_rate: baseline.avg_null_rate,
        });
    }

    alerts
}
