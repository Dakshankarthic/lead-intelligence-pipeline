use std::time::Instant;

use chrono::Utc;

use crate::adapters::SourceAdapter;
use crate::drift::{compute_null_rate, evaluate_drift};
use crate::error::IngestError;
use crate::models::RunTelemetry;
use crate::storage::SqliteStore;

/// Executes one complete ingestion pass: fetch -> normalize -> transactional upsert -> drift check.
pub async fn run_ingestion(
    adapter: &dyn SourceAdapter,
    store: &SqliteStore,
    batch_size: usize,
) -> Result<RunTelemetry, IngestError> {
    let start = Instant::now();
    let source = adapter.source_name().to_string();
    let run_id = format!(
        "run-{}-{}",
        source,
        Utc::now().timestamp_nanos_opt().unwrap_or(0)
    );

    let baseline = store.fetch_7day_baseline(&source).await?;
    let batch = adapter.fetch().await?;
    let pulled = batch.records.len();
    let null_rate = compute_null_rate(&batch.records);

    let mut total_inserted = 0usize;
    let mut total_skipped = 0usize;
    let effective_chunk = batch_size.max(1);

    for chunk in batch.records.chunks(effective_chunk) {
        let (ins, skip) = store.upsert_batch(chunk).await?;
        total_inserted += ins;
        total_skipped += skip;
    }

    let drift_alerts = evaluate_drift(&source, pulled, null_rate, baseline);

    let telemetry = RunTelemetry {
        run_id,
        source,
        pulled,
        inserted: total_inserted,
        skipped_duplicates: total_skipped,
        malformed: batch.malformed,
        null_rate,
        drift_alerts,
        duration_ms: start.elapsed().as_millis(),
    };

    store.record_run(&telemetry).await?;
    Ok(telemetry)
}
