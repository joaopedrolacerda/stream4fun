use std::net::SocketAddr;
use std::path::PathBuf;
use stream4fun_core::db::Database;
use stream4fun_server::{
    build_router, ensure_default_catalog, AppState, DEFAULT_CINEMETA_URL,
};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env().add_directive("info".parse()?))
        .init();

    let data_dir = PathBuf::from("data");
    let db = Database::open(&data_dir.join("stream4fun.db"))?;
    let state = AppState::new(db, data_dir.join("downloads"))?;
    ensure_default_catalog(&state, DEFAULT_CINEMETA_URL).await;
    state.warm_manifests();
    let app = build_router(state);

    let addr: SocketAddr = "127.0.0.1:8765".parse()?;
    tracing::info!("Stream4Fun server listening on http://{addr}");
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app).await?;
    Ok(())
}
