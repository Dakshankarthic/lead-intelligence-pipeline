use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};

use worker::alerts::{AlertService, AlertWorker, DEFAULT_ALERT_FLUSH_TIMEOUT, WebhookConfig};
use worker::api;
use worker::config::{AppSettings, Config, HandlerKind};
use worker::handler::{JobHandler, MockHandler};
use worker::http_handler::HttpHandler;
use worker::store::JobStore;
use worker::worker::{WorkerError, WorkerPool};

const HTTP_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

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

    let config = match Config::from_env() {
        Ok(config) => config,
        Err(err) => {
            error!(error = %err, "invalid configuration");
            return ExitCode::FAILURE;
        }
    };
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
            flush_alerts(alert_worker).await;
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
                flush_alerts(alert_worker).await;
                store.close().await;
                return ExitCode::FAILURE;
            };
            let timeout = Duration::from_millis(config.request_timeout_ms);
            let handler = match HttpHandler::new(url, timeout) {
                Ok(handler) => handler,
                Err(err) => {
                    error!(error = %err, "failed to initialize http handler");
                    drop(alerts);
                    flush_alerts(alert_worker).await;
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
    let shutdown = CancellationToken::new();
    let signal_task = spawn_ctrl_c_handler(shutdown.clone());

    let exit_code = {
        let pool = match WorkerPool::with_alerts(store.clone(), handler, config, alerts.clone()) {
            Ok(pool) => Arc::new(pool),
            Err(err) => {
                error!(error = %err, "failed to create worker pool");
                signal_task.abort();
                drop(alerts);
                flush_alerts(alert_worker).await;
                store.close().await;
                return ExitCode::FAILURE;
            }
        };

        let listener = match TcpListener::bind(settings.bind_addr).await {
            Ok(listener) => listener,
            Err(err) => {
                error!(bind_addr = %settings.bind_addr, error = %err, "failed to bind http listener");
                drop(pool);
                signal_task.abort();
                drop(alerts);
                flush_alerts(alert_worker).await;
                store.close().await;
                return ExitCode::FAILURE;
            }
        };

        let router = api::router(store.clone(), pool.wake_handle(), alerts.clone());
        info!(bind_addr = %settings.bind_addr, "http server listening");

        let worker_pool = Arc::clone(&pool);
        let worker_shutdown = shutdown.clone();
        let mut worker_task =
            tokio::spawn(
                async move { worker_pool.run_service_with_shutdown(worker_shutdown).await },
            );

        let server_shutdown = shutdown.clone();
        let mut server_task = tokio::spawn(async move {
            axum::serve(listener, router)
                .with_graceful_shutdown(server_shutdown.cancelled_owned())
                .await
        });

        tokio::select! {
            _ = shutdown.cancelled() => {
                let server_ok = api::finish_server_shutdown(server_task, HTTP_SHUTDOWN_TIMEOUT).await;
                let worker_ok = match worker_task.await {
                    Ok(Ok(())) => true,
                    Ok(Err(err)) => {
                        let error_code = worker_error_code(&err);
                        error!(error = %err, "worker stopped with error during shutdown");
                        alerts.record_worker_stopped(error_code);
                        false
                    }
                    Err(_) => {
                        error!("worker task terminated unexpectedly during shutdown");
                        alerts.record_worker_stopped("worker_panicked");
                        false
                    }
                };
                if server_ok && worker_ok {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::FAILURE
                }
            }
            serve_res = &mut server_task => {
                shutdown.cancel();
                let _ = worker_task.await;
                if let Ok(Err(err)) = serve_res {
                    error!(error = %err, "http server failed");
                } else if serve_res.is_err() {
                    error!("http server task terminated unexpectedly");
                }
                ExitCode::FAILURE
            }
            worker_res = &mut worker_task => {
                shutdown.cancel();
                let error_code = match &worker_res {
                    Ok(Ok(())) => "worker_unexpected_stop",
                    Ok(Err(err)) => worker_error_code(err),
                    Err(_) => "worker_panicked",
                };
                alerts.record_worker_stopped(error_code);
                let _ = api::finish_server_shutdown(server_task, HTTP_SHUTDOWN_TIMEOUT).await;
                ExitCode::FAILURE
            }
        }
    };

    drop(alerts);
    flush_alerts(alert_worker).await;
    store.close().await;
    signal_task.abort();
    let _ = signal_task.await;
    info!("shutdown complete");
    exit_code
}

fn spawn_ctrl_c_handler(shutdown: CancellationToken) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            info!(
                "Ctrl+C received; starting graceful shutdown (press Ctrl+C again to exit immediately)"
            );
            shutdown.cancel();
        }
        if tokio::signal::ctrl_c().await.is_ok() {
            error!("second Ctrl+C received; exiting immediately");
            std::process::exit(130);
        }
    })
}

fn worker_error_code(err: &WorkerError) -> &'static str {
    match err {
        WorkerError::Store(_) => "store_error",
        WorkerError::Config(_) => "config_error",
        WorkerError::SemaphoreClosed => "semaphore_closed",
        WorkerError::TaskJoin => "task_join",
    }
}

async fn flush_alerts(alert_worker: Option<AlertWorker>) {
    if let Some(worker) = alert_worker {
        worker
            .finish_with_timeout(DEFAULT_ALERT_FLUSH_TIMEOUT)
            .await;
    }
}
