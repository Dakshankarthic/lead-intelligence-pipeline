use std::process::ExitCode;

use serde_json::json;
use tracing::{error, info, warn};

use worker::config::Config;
use worker::handler::MockHandler;
use worker::job::Job;
use worker::store::JobStore;
use worker::worker::WorkerPool;

const DEFAULT_DB_PATH: &str = "jobs.db";

#[tokio::main]
async fn main() -> ExitCode {
    if let Err(err) = tracing_subscriber::fmt().json().try_init() {
        eprintln!("failed to initialize logger: {err}");
        return ExitCode::FAILURE;
    }

    let config = Config::default();
    if let Err(err) = config.validate() {
        error!(error = %err, "invalid configuration");
        return ExitCode::FAILURE;
    }
    info!(?config, "configuration validated");

    warn!("mock handler enabled; returning UNKNOWN");

    let store = match JobStore::open(DEFAULT_DB_PATH).await {
        Ok(store) => store,
        Err(err) => {
            error!(error = %err, "failed to open job store");
            return ExitCode::FAILURE;
        }
    };

    let sample_jobs = [
        Job {
            id: "sample-job-1".to_string(),
            payload: json!({ "kind": "demo" }),
        },
        Job {
            id: "sample-job-2".to_string(),
            payload: json!({ "kind": "demo" }),
        },
    ];

    for job in &sample_jobs {
        match store.enqueue(job).await {
            Ok(inserted) => {
                let status = if inserted { "pending" } else { "existing" };
                info!(job_id = %job.id, status);
            }
            Err(err) => {
                error!(job_id = %job.id, error = %err, "failed to enqueue sample job");
                store.close().await;
                return ExitCode::FAILURE;
            }
        }
    }

    let pool = match WorkerPool::new(store.clone(), MockHandler::succeeding(), config) {
        Ok(pool) => pool,
        Err(err) => {
            error!(error = %err, "failed to create worker pool");
            store.close().await;
            return ExitCode::FAILURE;
        }
    };

    if let Err(err) = pool.run_drain().await {
        error!(error = %err, "worker pool failed");
        store.close().await;
        return ExitCode::FAILURE;
    }

    match store.counts().await {
        Ok(counts) => {
            info!(
                pending = counts.pending,
                processing = counts.processing,
                done = counts.done,
                failed = counts.failed,
                "worker drain finished"
            );
            store.close().await;
            ExitCode::SUCCESS
        }
        Err(err) => {
            error!(error = %err, "failed to fetch job counts");
            store.close().await;
            ExitCode::FAILURE
        }
    }
}
