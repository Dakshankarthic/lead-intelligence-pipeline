use std::process::ExitCode;

use serde_json::json;
use tracing::{error, info};

use worker::config::Config;
use worker::handler::{JobHandler, MockHandler};
use worker::job::Job;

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

    let job = Job {
        id: "sample-job-1".to_string(),
        payload: json!({ "kind": "demo" }),
    };
    let handler = MockHandler::succeeding();

    match handler.execute(&job).await {
        Ok(()) => {
            info!(job_id = %job.id, "sample job completed");
            ExitCode::SUCCESS
        }
        Err(err) => {
            error!(
                job_id = %job.id,
                error = %err,
                retryable = err.is_retryable(),
                "sample job failed"
            );
            ExitCode::FAILURE
        }
    }
}
