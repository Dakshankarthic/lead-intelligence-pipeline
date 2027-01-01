use std::fs;

use m1_ingestion_rust::adapters::{HtmlPermitAdapter, JsonlFileAdapter};
use m1_ingestion_rust::models::DriftAlert;
use m1_ingestion_rust::pipeline::run_ingestion;
use m1_ingestion_rust::storage::SqliteStore;
use tempfile::tempdir;

#[tokio::test]
async fn idempotent_rerun_skips_all_duplicates() {
    let dir = tempdir().expect("tempdir");
    let db_path = dir.path().join("test.db");
    let jsonl_path = dir.path().join("feed.jsonl");

    let content = r#"
{"record_id":"R-1","raw_text":"Commercial bakery remodel","company_hint":"Joe's Bakery","address":"120 King St"}
{"record_id":"R-2","raw_text":"Dental clinic electrical","company_hint":"Bright Dental","address":"45 Queen St"}
{"record_id":"R-3","raw_text":"Commercial bakery remodel","company_hint":"  JOE'S  BAKERY ","address":"120 King St"}
{this is malformed json}
{"record_id":"R-4","raw_text":"   ","company_hint":"Empty Text Corp","address":"1 Main St"}
"#;
    fs::write(&jsonl_path, content).expect("write jsonl");

    let store = SqliteStore::connect(&db_path).await.expect("connect");
    let adapter = JsonlFileAdapter::new("permits", &jsonl_path, 100);

    // Run 1: R-1 & R-2 inserted; R-3 is duplicate content hash of R-1; 2 malformed lines skipped
    let run1 = run_ingestion(&adapter, &store, 10).await.expect("run 1");
    assert_eq!(run1.pulled, 3);
    assert_eq!(run1.inserted, 2);
    assert_eq!(run1.skipped_duplicates, 1);
    assert_eq!(run1.malformed, 2);
    assert!(run1.drift_alerts.is_empty());
    assert_eq!(store.total_records().await.expect("count"), 2);

    // Run 2: exact replay -> 0 inserted, 3 skipped duplicates
    let run2 = run_ingestion(&adapter, &store, 10).await.expect("run 2");
    assert_eq!(run2.inserted, 0);
    assert_eq!(run2.skipped_duplicates, 3);
    assert_eq!(store.total_records().await.expect("count"), 2);
}

#[tokio::test]
async fn html_class_change_triggers_zero_record_drift_alert() {
    let dir = tempdir().expect("tempdir");
    let db_path = dir.path().join("drift.db");
    let store = SqliteStore::connect(&db_path).await.expect("connect");

    // Website changed class from `permit-card` to `listing-item`
    let changed_html = r#"<div class="listing-item">Bakery Renovation</div>"#;
    let adapter = HtmlPermitAdapter::new("city_portal", changed_html, "div.permit-card");

    let telemetry = run_ingestion(&adapter, &store, 10).await.expect("run");
    assert_eq!(telemetry.pulled, 0);
    assert!(matches!(
        telemetry.drift_alerts.as_slice(),
        [DriftAlert::ZeroRecords { .. }]
    ));
}

#[tokio::test]
async fn volume_drop_exceeding_50_percent_triggers_alert() {
    let dir = tempdir().expect("tempdir");
    let db_path = dir.path().join("vol.db");
    let store = SqliteStore::connect(&db_path).await.expect("connect");

    // Baseline run with 4 valid cards
    let healthy_html = r#"
        <div class="permit-card" data-id="1" data-company="A" data-address="1 St">Work A</div>
        <div class="permit-card" data-id="2" data-company="B" data-address="2 St">Work B</div>
        <div class="permit-card" data-id="3" data-company="C" data-address="3 St">Work C</div>
        <div class="permit-card" data-id="4" data-company="D" data-address="4 St">Work D</div>
    "#;
    let healthy = HtmlPermitAdapter::new("city_portal", healthy_html, "div.permit-card");
    let r1 = run_ingestion(&healthy, &store, 10).await.expect("r1");
    assert_eq!(r1.inserted, 4);
    assert!(r1.drift_alerts.is_empty());

    // Next day: only 1 card (75% drop) -> VolumeDrop alert fires
    let degraded_html =
        r#"<div class="permit-card" data-id="5" data-company="E" data-address="5 St">Work E</div>"#;
    let degraded = HtmlPermitAdapter::new("city_portal", degraded_html, "div.permit-card");
    let r2 = run_ingestion(&degraded, &store, 10).await.expect("r2");
    assert!(r2
        .drift_alerts
        .iter()
        .any(|a| matches!(a, DriftAlert::VolumeDrop { .. })));
}

#[tokio::test]
async fn null_rate_spike_triggers_alert() {
    let dir = tempdir().expect("tempdir");
    let db_path = dir.path().join("nulls.db");
    let store = SqliteStore::connect(&db_path).await.expect("connect");

    let missing_fields_html = r#"
        <div class="permit-card" data-id="10">Work without company or address</div>
        <div class="permit-card" data-id="11">Another missing metadata item</div>
    "#;
    let adapter = HtmlPermitAdapter::new("city_portal", missing_fields_html, "div.permit-card");
    let telemetry = run_ingestion(&adapter, &store, 10).await.expect("run");
    assert!((telemetry.null_rate - 1.0).abs() < f64::EPSILON);
    assert!(telemetry
        .drift_alerts
        .iter()
        .any(|a| matches!(a, DriftAlert::NullRateSpike { .. })));
}
