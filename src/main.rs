use std::process::ExitCode;
use std::sync::Arc;

use tokio::net::TcpListener;
use tracing::{error, info, warn};

use worker::api;
use worker::config::{AppSettings, Config};
use worker::handler::MockHandler;
use worker::store::JobStore;
use worker::worker::WorkerPool;

#[tokio::main]
async fn main() -> ExitCode {
    if let Err(err) = tracing_subscriber::fmt().json().try_init() {
        eprintln!("failed to initialize logger: {err}");
        return ExitCode::FAILURE;
    }

    let settings = match AppSettings::from_env() {
        Ok(settings) => settings,
        Err(err) => {
            error!(error = %err, "invalid startup settings");
            return ExitCode::FAILURE;
        }
    };

    let config = Config::default();
    if let Err(err) = config.validate() {
        error!(error = %err, "invalid configuration");
        return ExitCode::FAILURE;
    }
    info!(?config, bind_addr = %settings.bind_addr, db_path = %settings.db_path, "configuration validated");

    warn!("mock handler enabled; returning UNKNOWN");

    let store = match JobStore::open(&settings.db_path).await {
        Ok(store) => store,
        Err(err) => {
            error!(error = %err, "failed to open job store");
            return ExitCode::FAILURE;
        }
    };

    let pool = match WorkerPool::new(store.clone(), MockHandler::succeeding(), config) {
        Ok(pool) => Arc::new(pool),
        Err(err) => {
            error!(error = %err, "failed to create worker pool");
            store.close().await;
            return ExitCode::FAILURE;
        }
    };

    let listener = match TcpListener::bind(settings.bind_addr).await {
        Ok(listener) => listener,
        Err(err) => {
            error!(bind_addr = %settings.bind_addr, error = %err, "failed to bind http listener");
            store.close().await;
            return ExitCode::FAILURE;
        }
    };

    let router = api::router(store.clone(), pool.wake_handle());
    info!(bind_addr = %settings.bind_addr, "http server listening");

    let worker_pool = Arc::clone(&pool);
    let mut worker_task = tokio::spawn(async move { worker_pool.run_service().await });
    let server_future = axum::serve(listener, router);

    tokio::select! {
        serve_res = server_future => {
            worker_task.abort();
            let _ = worker_task.await;
            store.close().await;
            if let Err(err) = serve_res {
                error!(error = %err, "http server failed");
                return ExitCode::FAILURE;
            }
            ExitCode::SUCCESS
        }
        worker_res = &mut worker_task => {
            match worker_res {
                Ok(Ok(())) => error!("worker stopped unexpectedly"),
                Ok(Err(err)) => error!(error = %err, "worker stopped with error"),
                Err(_) => error!("worker task terminated unexpectedly"),
            }
            store.close().await;
            ExitCode::FAILURE
        }
    }
}
