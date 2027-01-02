use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use tokio::net::TcpListener;
use tracing::{error, info, warn};

use worker::api;
use worker::config::{AppSettings, Config, HandlerKind};
use worker::handler::{JobHandler, MockHandler};
use worker::http_handler::HttpHandler;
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
    info!(?config, bind_addr = %settings.bind_addr, db_path = %settings.db_path, handler = ?settings.handler, "configuration validated");

    let store = match JobStore::open(&settings.db_path).await {
        Ok(store) => store,
        Err(err) => {
            error!(error = %err, "failed to open job store");
            return ExitCode::FAILURE;
        }
    };

    match settings.handler {
        HandlerKind::Mock => {
            warn!("mock handler enabled; returning UNKNOWN");
            run_server(settings, config, store, MockHandler::succeeding()).await
        }
        HandlerKind::Http => {
            let Some(url) = settings.llm_service_url.clone() else {
                error!("LLM_SERVICE_URL is required when HANDLER=http");
                store.close().await;
                return ExitCode::FAILURE;
            };
            let timeout = Duration::from_millis(config.request_timeout_ms);
            let handler = match HttpHandler::new(url, timeout) {
                Ok(handler) => handler,
                Err(err) => {
                    error!(error = %err, "failed to initialize http handler");
                    store.close().await;
                    return ExitCode::FAILURE;
                }
            };
            run_server(settings, config, store, handler).await
        }
    }
}

async fn run_server<H>(
    settings: AppSettings,
    config: Config,
    store: JobStore,
    handler: H,
) -> ExitCode
where
    H: JobHandler + Send + Sync + 'static,
{
    let pool = match WorkerPool::new(store.clone(), handler, config) {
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
