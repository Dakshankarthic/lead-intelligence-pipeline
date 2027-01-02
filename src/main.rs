use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use tokio::net::TcpListener;
use tracing::{error, info, warn};

use worker::alerts::{AlertService, AlertWorker, WebhookConfig};
use worker::api;
use worker::config::{AppSettings, Config, HandlerKind};
use worker::handler::{JobHandler, MockHandler};
use worker::http_handler::HttpHandler;
use worker::store::JobStore;
use worker::worker::{WorkerError, WorkerPool};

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
    info!(
        ?config,
        bind_addr = %settings.bind_addr,
        db_path = %settings.db_path,
        handler = ?settings.handler,
        webhook_configured = settings.alert_webhook_url.is_some(),
        webhook_format = ?settings.alert_webhook_format,
        "configuration validated"
    );

    let (alerts, alert_worker) = match &settings.alert_webhook_url {
        Some(url) => {
            let webhook_cfg = WebhookConfig::new(url.clone(), settings.alert_webhook_format);
            match AlertService::with_webhook(webhook_cfg) {
                Ok((service, worker)) => (service, Some(worker)),
                Err(err) => {
                    error!(error = %err, "failed to initialize alert webhook");
                    return ExitCode::FAILURE;
                }
            }
        }
        None => {
            warn!("ALERT_WEBHOOK_URL is not set; alerts will be logged only");
            (AlertService::log_only(), None)
        }
    };

    let store = match JobStore::open(&settings.db_path).await {
        Ok(store) => store,
        Err(err) => {
            error!(error = %err, "failed to open job store");
            drop(alerts);
            if let Some(worker) = alert_worker {
                worker.finish().await;
            }
            return ExitCode::FAILURE;
        }
    };

    match settings.handler {
        HandlerKind::Mock => {
            warn!("mock handler enabled; returning UNKNOWN");
            run_server(
                settings,
                config,
                store,
                MockHandler::succeeding(),
                alerts,
                alert_worker,
            )
            .await
        }
        HandlerKind::Http => {
            let Some(url) = settings.llm_service_url.clone() else {
                error!("LLM_SERVICE_URL is required when HANDLER=http");
                drop(alerts);
                if let Some(worker) = alert_worker {
                    worker.finish().await;
                }
                store.close().await;
                return ExitCode::FAILURE;
            };
            let timeout = Duration::from_millis(config.request_timeout_ms);
            let handler = match HttpHandler::new(url, timeout) {
                Ok(handler) => handler,
                Err(err) => {
                    error!(error = %err, "failed to initialize http handler");
                    drop(alerts);
                    if let Some(worker) = alert_worker {
                        worker.finish().await;
                    }
                    store.close().await;
                    return ExitCode::FAILURE;
                }
            };
            run_server(settings, config, store, handler, alerts, alert_worker).await
        }
    }
}

async fn run_server<H>(
    settings: AppSettings,
    config: Config,
    store: JobStore,
    handler: H,
    alerts: AlertService,
    alert_worker: Option<AlertWorker>,
) -> ExitCode
where
    H: JobHandler + Send + Sync + 'static,
{
    let exit_code = {
        let pool = match WorkerPool::with_alerts(store.clone(), handler, config, alerts.clone()) {
            Ok(pool) => Arc::new(pool),
            Err(err) => {
                error!(error = %err, "failed to create worker pool");
                drop(alerts);
                if let Some(worker) = alert_worker {
                    worker.finish().await;
                }
                store.close().await;
                return ExitCode::FAILURE;
            }
        };

        let listener = match TcpListener::bind(settings.bind_addr).await {
            Ok(listener) => listener,
            Err(err) => {
                error!(bind_addr = %settings.bind_addr, error = %err, "failed to bind http listener");
                drop(pool);
                drop(alerts);
                if let Some(worker) = alert_worker {
                    worker.finish().await;
                }
                store.close().await;
                return ExitCode::FAILURE;
            }
        };

        let router = api::router(store.clone(), pool.wake_handle(), alerts.clone());
        info!(bind_addr = %settings.bind_addr, "http server listening");

        let worker_pool = Arc::clone(&pool);
        let mut worker_task = tokio::spawn(async move { worker_pool.run_service().await });
        let server_future = axum::serve(listener, router);

        tokio::select! {
            serve_res = server_future => {
                worker_task.abort();
                let _ = worker_task.await;
                if let Err(err) = serve_res {
                    error!(error = %err, "http server failed");
                    ExitCode::FAILURE
                } else {
                    ExitCode::SUCCESS
                }
            }
            worker_res = &mut worker_task => {
                let error_code = match worker_res {
                    Ok(Ok(())) => "worker_unexpected_stop",
                    Ok(Err(WorkerError::Store(_))) => "store_error",
                    Ok(Err(WorkerError::Config(_))) => "config_error",
                    Ok(Err(WorkerError::SemaphoreClosed)) => "semaphore_closed",
                    Ok(Err(WorkerError::TaskJoin)) => "task_join",
                    Err(_) => "worker_panicked",
                };
                alerts.record_worker_stopped(error_code);
                ExitCode::FAILURE
            }
        }
    };

    drop(alerts);
    if let Some(worker) = alert_worker {
        worker.finish().await;
    }
    store.close().await;
    exit_code
}
