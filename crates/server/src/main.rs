use std::sync::Arc;
use std::time::Duration;
use stream4fun_core::db::Database;
use stream4fun_server::{
    build_router, ensure_default_catalog, Access, AppState, Config, UpdateChecker,
    DEFAULT_CINEMETA_URL,
};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let config = Config::from_env()?;
    if std::env::args().any(|arg| arg == "--healthcheck") {
        return check_health(config.address.port()).await;
    }
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env().add_directive("info".parse()?))
        .init();

    let db = Database::open(&config.data_dir.join("stream4fun.db"))?;
    let mut state = AppState::new(db, config.data_dir.join("downloads"))?;
    state.access = Arc::new(Access::new(config.password, config.allowed_hosts));
    if !config.check_updates {
        state.updates = Arc::new(UpdateChecker::with_url(state.media_http.clone(), None));
    }
    ensure_default_catalog(&state, DEFAULT_CINEMETA_URL).await;
    state.warm_manifests();
    let app = build_router(state);

    let listener = tokio::net::TcpListener::bind(config.address).await?;
    tracing::info!("Stream4Fun server listening on http://{}", config.address);
    // Does not wait for open connections: a video being played would hold the shutdown.
    tokio::select! {
        result = axum::serve(listener, app) => result?,
        () = shutdown_requested() => tracing::info!("shutting down"),
    }
    Ok(())
}

/// Containers run this as their main process, which only stops on signals it handles.
async fn shutdown_requested() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        if let Ok(mut terminate) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = terminate.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
            return;
        }
    }
    if tokio::signal::ctrl_c().await.is_err() {
        std::future::pending::<()>().await;
    }
}

/// Used by the container's health check, since the image has no HTTP client installed.
async fn check_health(port: u16) -> anyhow::Result<()> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()?
        .get(format!("http://127.0.0.1:{port}/api/health"))
        .send()
        .await?
        .error_for_status()?;
    Ok(())
}
