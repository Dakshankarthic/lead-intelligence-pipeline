#![deny(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;

use m1_ingestion_rust::adapters::JsonlFileAdapter;
use m1_ingestion_rust::error::IngestError;
use m1_ingestion_rust::pipeline::run_ingestion;
use m1_ingestion_rust::storage::SqliteStore;

fn parse_arg(args: &[String], flag: &str, default: &str) -> String {
    args.windows(2)
        .find(|w| w[0] == flag)
        .map(|w| w[1].clone())
        .unwrap_or_else(|| default.to_string())
}

#[tokio::main]
async fn main() -> Result<(), IngestError> {
    tracing_subscriber::fmt()
        .json()
        .with_env_filter("info")
        .init();

    let args: Vec<String> = std::env::args().collect();
    let input = PathBuf::from(parse_arg(&args, "--input", "fixtures/sample_permits.jsonl"));
    let db = PathBuf::from(parse_arg(&args, "--db", "leads.db"));
    let source = parse_arg(&args, "--source", "public_permits");

    let store = SqliteStore::connect(&db).await?;
    let adapter = JsonlFileAdapter::new(source, input, 50_000);
    let telemetry = run_ingestion(&adapter, &store, 500).await?;

    let json = serde_json::to_string_pretty(&telemetry)?;
    println!("{json}");
    Ok(())
}
