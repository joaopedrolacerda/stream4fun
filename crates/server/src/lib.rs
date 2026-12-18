mod auth;
mod config;
mod guard;
mod hls;
mod recommendations;
mod update;

pub use auth::Access;
pub use config::Config;
pub use update::UpdateChecker;

use axum::{
    body::Body,
    extract::{Path, Query, State},
    http::{header, HeaderMap, StatusCode},
    middleware::from_fn_with_state,
    response::{Html, IntoResponse, Response},
    routing::{delete, get, post, put},
    Json, Router,
};
use futures_util::{future::join_all, stream, StreamExt};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::convert::Infallible;
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use stream4fun_core::{
    addon::{classify, seasons, AddonClient, InstalledAddon, Manifest, ManifestCache, ManifestStatus, PublishedAddon,
        StreamItem, SubtitleItem, VideoEpisode},
    cast::{CastPlayRequest, DlnaTarget, MediaTarget},
    db::Database,
    download::{DownloadEngine, DownloadManager, DownloadSource, ExternalRpcEngine, HttpDownloadEngine},
    error::{CoreError, CoreResult},
    monitor::{DirectHttpPreferredFilter, MonitorService, QualityPreferenceFilter, StreamFilter, WatchlistEntry},
    recommend::{AniListSource, AnimeListAccount, ImdbSource, RecommendationService, TvMazeSource},
};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

#[derive(Clone)]
pub struct AppState {
    pub db: Database,
    pub addon_client: AddonClient,
    pub manifests: ManifestCache,
    /// Shared so playback reuses connections across Range requests. It has no total
    /// timeout, since a video response stays open for as long as it plays.
    pub media_http: reqwest::Client,
    pub recommendations: Arc<RecommendationService>,
    pub anime_list: Arc<AnimeListAccount>,
    pub downloads: DownloadManager,
    pub monitor: Arc<MonitorService>,
    pub cast_targets: Arc<HashMap<String, Arc<dyn MediaTarget>>>,
    pub access: Arc<Access>,
    pub updates: Arc<UpdateChecker>,
}

impl AppState {
    pub fn new(db: Database, downloads_dir: PathBuf) -> anyhow::Result<Self> {
        let addon_client = AddonClient::new(15)?;
        let engines: Vec<Arc<dyn DownloadEngine>> = vec![
            Arc::new(HttpDownloadEngine::new()?),
            Arc::new(ExternalRpcEngine::new(None)?),
        ];
        let downloads = DownloadManager::new(downloads_dir, db.clone(), engines);
        let filters: Vec<Arc<dyn StreamFilter>> = vec![
            Arc::new(QualityPreferenceFilter),
            Arc::new(DirectHttpPreferredFilter),
        ];
        let monitor = Arc::new(MonitorService::new(
            addon_client.clone(),
            db.clone(),
            downloads.clone(),
            filters,
        ));

        let mut cast_targets: HashMap<String, Arc<dyn MediaTarget>> = HashMap::new();
        let dlna: Arc<dyn MediaTarget> = Arc::new(DlnaTarget::new()?);
        cast_targets.insert(dlna.protocol().to_string(), dlna);

        let media_http = reqwest::Client::builder()
            .user_agent(concat!("Stream4Fun/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(10))
            .build()?;

        let cinemeta_base = DEFAULT_CINEMETA_URL.trim_end_matches("/manifest.json");
        let recommendations = Arc::new(RecommendationService::new(vec![
            Arc::new(TvMazeSource::new(media_http.clone())),
            Arc::new(AniListSource::new(media_http.clone())),
            Arc::new(ImdbSource::new(addon_client.clone(), cinemeta_base)),
        ]));

        Ok(Self {
            db,
            updates: Arc::new(UpdateChecker::new(media_http.clone())),
            recommendations,
            anime_list: Arc::new(AnimeListAccount::new(AniListSource::new(media_http.clone()))),
            manifests: ManifestCache::new(addon_client.clone()),
            media_http,
            addon_client,
            downloads,
            monitor,
            cast_targets: Arc::new(cast_targets),
            access: Arc::default(),
        })
    }

    /// Loads manifests in background so the first screen does not wait for slow addons.
    pub fn warm_manifests(&self) {
        let state = self.clone();
        tokio::spawn(async move {
            let addons = state.db.list_addons().unwrap_or_default();
            join_all(addons.iter().map(|a| state.manifests.get(&a.manifest_url))).await;
        });
    }

    fn enabled_addons(&self) -> CoreResult<Vec<InstalledAddon>> {
        Ok(self.db.list_addons()?.into_iter().filter(|a| a.enabled).collect())
    }

    async fn addon_supports(
        &self,
        addon: &InstalledAddon,
        resource: &str,
        media_type: &str,
        id: &str,
    ) -> bool {
        match self.manifests.status(&addon.manifest_url).await {
            ManifestStatus::Available(manifest) => manifest.supports(resource, media_type, id),
            ManifestStatus::Unavailable => true,
            ManifestStatus::Offline => false,
        }
    }
}

/// How long responses that merge every addon wait for the slowest one.
const AGGREGATE_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_CONCURRENT_ADDONS: usize = 32;

/// Queries all addons concurrently, keeping addon order and dropping those that time out.
async fn collect_from_addons<T, F, Fut>(addons: Vec<InstalledAddon>, query: F) -> Vec<T>
where
    F: Fn(InstalledAddon) -> Fut,
    Fut: Future<Output = Vec<T>>,
{
    let pending = addons
        .into_iter()
        .map(|addon| tokio::time::timeout(AGGREGATE_TIMEOUT, query(addon)));
    join_all(pending)
        .await
        .into_iter()
        .flat_map(Result::unwrap_or_default)
        .collect()
}

/// Streams NDJSON with one `{"<key>": [...]}` line per addon as soon as it answers, so a
/// slow addon never delays the others.
fn ndjson_per_addon<T, F, Fut>(
    addons: Vec<InstalledAddon>,
    key: &'static str,
    query: F,
) -> Result<Response, ApiError>
where
    T: Serialize + Send + 'static,
    F: Fn(InstalledAddon) -> Fut + Send + 'static,
    Fut: Future<Output = Vec<T>> + Send + 'static,
{
    let lines = stream::iter(addons)
        .map(query)
        .buffer_unordered(MAX_CONCURRENT_ADDONS)
        .filter(|items| std::future::ready(!items.is_empty()))
        .map(move |items| Ok::<_, Infallible>(format!("{}\n", serde_json::json!({ key: items }))));
    Response::builder()
        .header(header::CONTENT_TYPE, "application/x-ndjson")
        .body(Body::from_stream(lines))
        .map_err(|e| ApiError(CoreError::Cast(e.to_string())))
}

/// Centralized API error mapping (DRY).
pub struct ApiError(pub CoreError);

impl From<CoreError> for ApiError {
    fn from(err: CoreError) -> Self {
        Self(err)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = match &self.0 {
            CoreError::InvalidUrl(_) => StatusCode::BAD_REQUEST,
            CoreError::NotFound(_) => StatusCode::NOT_FOUND,
            CoreError::Http(err) if err.is_timeout() => StatusCode::GATEWAY_TIMEOUT,
            CoreError::Http(err) if err.is_connect() => StatusCode::BAD_GATEWAY,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        let body = serde_json::json!({ "error": self.0.to_string() });
        (status, Json(body)).into_response()
    }
}

pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/", get(index_html))
        .route("/login", get(auth::login_page).post(auth::login))
        .route("/logout", post(auth::logout))
        .route("/api/health", get(health))
        .route("/api/update", get(update::check))
        .route("/api/addons", get(list_addons).post(install_addon))
        .route("/api/addons/import-urls", post(import_addon_urls))
        .route("/api/addons/backup", get(export_addons).post(restore_addons))
        .route("/api/addons/import-stremio", post(import_stremio_addons))
        .route("/api/addons/details", get(list_addon_details))
        .route("/api/addons/discover", get(discover_addons))
        .route("/api/addons/:id", delete(delete_addon).patch(update_addon))
        .route(
            "/api/addons/:addon_id/catalog/:media_type/:catalog_id",
            get(browse_catalog),
        )
        .route("/api/addons/:addon_id/meta/:media_type/:id", get(browse_meta))
        .route(
            "/api/addons/:addon_id/stream/:media_type/:id",
            get(browse_streams),
        )
        .route("/api/catalogs", get(list_catalogs))
        .route("/api/search", get(search_all_addons))
        .route("/api/streams/:media_type/:id", get(aggregate_streams))
        .route("/api/streams/:media_type/:id/live", get(live_streams))
        .route("/api/subtitles/:media_type/:id", get(aggregate_subtitles))
        .route("/api/subtitles/:media_type/:id/live", get(live_subtitles))
        .route("/api/proxy-stream", get(proxy_stream))
        .route("/api/proxy-subtitle", get(proxy_subtitle))
        .route("/api/recommendations", get(recommendations::list))
        .route(
            "/api/recommendations/anilist",
            put(recommendations::connect_anilist).delete(recommendations::disconnect_anilist),
        )
        .route(
            "/api/history",
            post(recommendations::record_history).delete(recommendations::clear_history),
        )
        .route(
            "/api/progress",
            get(recommendations::list_progress).post(recommendations::save_progress),
        )
        .route("/api/watchlist", get(list_watchlist).post(add_watchlist))
        .route("/api/watchlist/:id", delete(delete_watchlist).patch(update_watchlist))
        .route("/api/monitor/run", post(run_monitor))
        .route("/api/downloads", get(list_downloads).post(enqueue_download))
        .route("/api/cast/play", post(cast_play))
        .route("/media/:download_id", get(serve_media))
        // The last layer added runs first: other sites are refused before anything else.
        .layer(from_fn_with_state(state.clone(), auth::require_login))
        .layer(from_fn_with_state(state.clone(), guard::only_own_page))
        .with_state(state)
}

const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

const LOGOUT_BUTTON: &str =
    r#"<form method="post" action="/logout"><button class="ghost">Sair</button></form>"#;

async fn index_html(State(state): State<AppState>) -> Html<String> {
    let page = tokio::fs::read_to_string("crates/server/src/ui.html")
        .await
        .unwrap_or_else(|_| include_str!("ui.html").to_string());
    let logout = if state.access.requires_login() { LOGOUT_BUTTON } else { "" };
    Html(page.replace("{{version}}", APP_VERSION).replace("{{logout}}", logout))
}

async fn health() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "status": "ok", "app": "stream4fun", "version": APP_VERSION }))
}

#[derive(Deserialize)]
struct InstallAddonRequest {
    url: String,
}

async fn list_addons(State(state): State<AppState>) -> Result<Json<Vec<InstalledAddon>>, ApiError> {
    Ok(Json(state.db.list_addons()?))
}

pub const DEFAULT_CINEMETA_URL: &str = "https://v3-cinemeta.strem.io/manifest.json";

/// Seeds the default metadata/catalog addon (e.g. Cinemeta) if not already installed.
pub async fn ensure_default_catalog(state: &AppState, manifest_url: &str) {
    let already_has = state
        .db
        .list_addons()
        .map(|list| {
            list.iter()
                .any(|a| a.manifest_url == manifest_url || a.id == "com.linvo.cinemeta")
        })
        .unwrap_or(false);
    if already_has {
        return;
    }
    if let Err(err) = install_single_addon(state, manifest_url).await {
        tracing::warn!(url = %manifest_url, error = %err, "failed to seed default catalog addon");
    }
}

pub async fn install_single_addon(
    state: &AppState,
    raw_url: &str,
) -> Result<InstalledAddon, CoreError> {
    let (manifest_url, base_url) = AddonClient::normalize_manifest_url(raw_url)?;
    let manifest = state.addon_client.fetch_manifest_patiently(&manifest_url).await?;
    let addon = InstalledAddon {
        id: manifest.id.clone(),
        name: manifest.name.clone(),
        manifest_url,
        base_url,
        version: manifest.version.clone(),
        enabled: true,
    };
    state.db.upsert_addon(&addon)?;
    state.manifests.put(&addon.manifest_url, manifest).await;
    Ok(addon)
}

async fn install_addon(
    State(state): State<AppState>,
    Json(req): Json<InstallAddonRequest>,
) -> Result<Json<InstalledAddon>, ApiError> {
    let addon = install_single_addon(&state, &req.url).await?;
    Ok(Json(addon))
}

#[derive(Serialize)]
struct ImportFailure {
    url: String,
    error: String,
}

#[derive(Serialize)]
struct ImportReport {
    installed: Vec<InstalledAddon>,
    failed: Vec<ImportFailure>,
}

async fn install_addon_batch(state: &AppState, urls: Vec<String>) -> ImportReport {
    let mut installed = Vec::new();
    let mut failed = Vec::new();
    for raw in urls {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        match install_single_addon(state, trimmed).await {
            Ok(addon) => installed.push(addon),
            Err(err) => failed.push(ImportFailure {
                url: trimmed.to_string(),
                error: err.to_string(),
            }),
        }
    }
    ImportReport { installed, failed }
}

#[derive(Deserialize)]
struct ImportUrlsRequest {
    urls: Vec<String>,
}

async fn import_addon_urls(
    State(state): State<AppState>,
    Json(req): Json<ImportUrlsRequest>,
) -> Json<ImportReport> {
    Json(install_addon_batch(&state, req.urls).await)
}

const BACKUP_APP: &str = "stream4fun";

/// File the user keeps to move their addons to another computer. It holds the full
/// addresses, which may include personal configuration codes.
#[derive(Serialize, Deserialize)]
struct AddonBackup {
    app: String,
    version: String,
    addons: Vec<InstalledAddon>,
}

async fn export_addons(State(state): State<AppState>) -> Result<Response, ApiError> {
    let backup = AddonBackup {
        app: BACKUP_APP.to_string(),
        version: APP_VERSION.to_string(),
        addons: state.db.list_addons()?,
    };
    let file = serde_json::to_string_pretty(&backup).map_err(CoreError::Serde)?;
    Response::builder()
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CONTENT_DISPOSITION, "attachment")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(file))
        .map_err(|e| ApiError(CoreError::Cast(e.to_string())))
}

/// Restores without contacting the addons, so the ones offline right now are kept too.
async fn restore_addons(
    State(state): State<AppState>,
    Json(backup): Json<AddonBackup>,
) -> Result<Json<ImportReport>, ApiError> {
    if backup.app != BACKUP_APP {
        return Err(ApiError(CoreError::InvalidUrl("not a Stream4Fun addon backup".into())));
    }
    let mut report = ImportReport { installed: Vec::new(), failed: Vec::new() };
    for addon in backup.addons {
        let url = addon.manifest_url.clone();
        match restore_addon(&state, addon) {
            Ok(addon) => report.installed.push(addon),
            Err(err) => report.failed.push(ImportFailure { url, error: err.to_string() }),
        }
    }
    state.warm_manifests();
    Ok(Json(report))
}

fn restore_addon(state: &AppState, addon: InstalledAddon) -> CoreResult<InstalledAddon> {
    let (manifest_url, base_url) = AddonClient::normalize_manifest_url(&addon.manifest_url)?;
    if addon.id.trim().is_empty() || addon.name.trim().is_empty() {
        return Err(CoreError::InvalidUrl("addon without id or name".into()));
    }
    let addon = InstalledAddon { manifest_url, base_url, ..addon };
    state.db.upsert_addon(&addon)?;
    Ok(addon)
}

#[derive(Deserialize)]
struct ImportStremioRequest {
    auth_key: Option<String>,
    email: Option<String>,
    password: Option<String>,
    api_base_url: Option<String>,
}

async fn import_stremio_addons(
    State(state): State<AppState>,
    Json(req): Json<ImportStremioRequest>,
) -> Result<Json<ImportReport>, ApiError> {
    let api_base = req
        .api_base_url
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("https://api.strem.io");

    let auth_key = match req.auth_key.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(k) => k.trim().to_string(),
        None => {
            let email = req
                .email
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| {
                    ApiError(CoreError::InvalidUrl(
                        "informe auth_key ou email/senha do Stremio".into(),
                    ))
                })?;
            let password = req
                .password
                .as_deref()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    ApiError(CoreError::InvalidUrl("informe a senha do Stremio".into()))
                })?;
            state
                .addon_client
                .fetch_stremio_auth_key(api_base, email, password)
                .await?
        }
    };

    let urls = state
        .addon_client
        .fetch_stremio_collection(api_base, &auth_key)
        .await?;
    Ok(Json(install_addon_batch(&state, urls).await))
}

#[derive(Serialize)]
struct AddonDetails {
    #[serde(flatten)]
    addon: InstalledAddon,
    status: &'static str,
    description: Option<String>,
    logo: Option<String>,
    resources: Vec<String>,
    topics: Vec<&'static str>,
    languages: Vec<&'static str>,
    configure_url: Option<String>,
}

impl AddonDetails {
    fn new(addon: InstalledAddon, manifest_status: ManifestStatus) -> Self {
        let status = match &manifest_status {
            // Installed through its generic address: it answers, but offers nothing yet.
            ManifestStatus::Available(m) if m.requires_configuration() => "setup",
            ManifestStatus::Available(_) => "online",
            ManifestStatus::Unavailable => "unavailable",
            ManifestStatus::Offline => "offline",
        };
        let manifest = manifest_status.manifest();
        let manifest = manifest.as_deref();
        Self {
            status,
            description: manifest.and_then(|m| m.description.clone()),
            logo: manifest.and_then(|m| m.logo_url()).map(str::to_string),
            topics: manifest.map(classify::topics).unwrap_or_default(),
            languages: manifest.map(classify::languages).unwrap_or_default(),
            resources: manifest
                .map(|m| m.resource_names().into_iter().map(str::to_string).collect())
                .unwrap_or_default(),
            configure_url: manifest
                .filter(|m| m.is_configurable())
                .map(|_| format!("{}/configure", addon.base_url)),
            addon,
        }
    }
}

/// Installed addons plus what their manifests say and whether they are reachable.
async fn list_addon_details(
    State(state): State<AppState>,
) -> Result<Json<Vec<AddonDetails>>, ApiError> {
    let details = state.db.list_addons()?.into_iter().map(|addon| {
        let state = &state;
        async move {
            let status = state.manifests.status(&addon.manifest_url).await;
            AddonDetails::new(addon, status)
        }
    });
    Ok(Json(join_all(details).await))
}

#[derive(Serialize)]
struct DiscoveredAddon {
    id: String,
    name: String,
    version: String,
    manifest_url: String,
    description: Option<String>,
    logo: Option<String>,
    resources: Vec<String>,
    topics: Vec<&'static str>,
    languages: Vec<&'static str>,
    configure_url: Option<String>,
    configuration_required: bool,
    installed: bool,
}

impl DiscoveredAddon {
    fn new(published: PublishedAddon, installed: &[InstalledAddon]) -> Self {
        let PublishedAddon { transport_url, manifest } = published;
        let base_url = transport_url.trim_end_matches("/manifest.json");
        let needs_setup = manifest.requires_configuration();
        Self {
            configure_url: manifest
                .is_configurable()
                .then(|| format!("{base_url}/configure")),
            configuration_required: needs_setup,
            installed: installed
                .iter()
                .any(|a| a.id == manifest.id || a.manifest_url == transport_url),
            logo: manifest.logo_url().map(str::to_string),
            topics: classify::topics(&manifest),
            languages: classify::languages(&manifest),
            resources: manifest.resource_names().into_iter().map(str::to_string).collect(),
            id: manifest.id,
            name: manifest.name,
            version: manifest.version,
            description: manifest.description,
            manifest_url: transport_url,
        }
    }
}

/// Addons published by the installed ones through the protocol's `addon_catalog` resource.
async fn discover_addons(
    State(state): State<AppState>,
) -> Result<Json<Vec<DiscoveredAddon>>, ApiError> {
    let published =
        collect_from_addons(state.enabled_addons()?, |addon| published_addons(&state, addon)).await;
    let installed = state.db.list_addons()?;
    let mut seen = std::collections::HashSet::new();
    let found = published
        .into_iter()
        .filter(|p| !p.manifest.is_adult() && seen.insert(p.manifest.id.clone()))
        .map(|p| DiscoveredAddon::new(p, &installed))
        .collect();
    Ok(Json(found))
}

async fn published_addons(state: &AppState, addon: InstalledAddon) -> Vec<PublishedAddon> {
    let Some(manifest) = state.manifests.get(&addon.manifest_url).await else {
        return Vec::new();
    };
    let catalogs = manifest.addon_catalog_keys().into_iter().map(|(media_type, id)| {
        state
            .addon_client
            .fetch_addon_catalog(&addon.base_url, media_type, id)
    });
    join_all(catalogs).await.into_iter().flatten().flatten().collect()
}

#[derive(Deserialize)]
struct UpdateAddonRequest {
    enabled: bool,
}

async fn update_addon(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<UpdateAddonRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if !state.db.set_addon_enabled(&id, req.enabled)? {
        return Err(ApiError(CoreError::NotFound(format!("addon {id}"))));
    }
    Ok(Json(serde_json::json!({ "id": id, "enabled": req.enabled })))
}

async fn delete_addon(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let deleted = state.db.delete_addon(&id)?;
    Ok(Json(serde_json::json!({ "deleted": deleted })))
}

fn find_addon(db: &Database, addon_id: &str) -> Result<InstalledAddon, ApiError> {
    db.list_addons()?
        .into_iter()
        .find(|a| a.id == addon_id)
        .ok_or_else(|| ApiError(CoreError::NotFound(format!("addon {addon_id}"))))
}

#[derive(Deserialize)]
struct SearchQuery {
    search: Option<String>,
}

async fn browse_catalog(
    State(state): State<AppState>,
    Path((addon_id, media_type, catalog_id)): Path<(String, String, String)>,
    Query(query): Query<SearchQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let addon = find_addon(&state.db, &addon_id)?;
    let resp = state
        .addon_client
        .fetch_catalog(&addon.base_url, &media_type, &catalog_id, query.search.as_deref())
        .await?;
    Ok(Json(serde_json::to_value(resp).map_err(CoreError::Serde)?))
}

async fn browse_meta(
    State(state): State<AppState>,
    Path((addon_id, media_type, id)): Path<(String, String, String)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let addon = find_addon(&state.db, &addon_id)?;
    let mut resp = state
        .addon_client
        .fetch_meta(&addon.base_url, &media_type, &id)
        .await?;
    if media_type != "movie" && !id.starts_with("tt") {
        if let Some(imdb_id) = resp.meta.imdb_id.as_str() {
            let episodes = imdb_episodes(&state, imdb_id).await;
            seasons::merge_imdb_seasons(&mut resp.meta, episodes);
        }
    }
    Ok(Json(serde_json::to_value(resp).map_err(CoreError::Serde)?))
}

/// Episodes of an IMDb series from the first installed addon that has them.
async fn imdb_episodes(state: &AppState, imdb_id: &str) -> Vec<VideoEpisode> {
    let addons = state.enabled_addons().unwrap_or_default();
    let lists = collect_from_addons(addons, |addon| async move {
        if !state.addon_supports(&addon, "meta", "series", imdb_id).await {
            return Vec::new();
        }
        match state.addon_client.fetch_meta(&addon.base_url, "series", imdb_id).await {
            Ok(resp) if !resp.meta.videos.is_empty() => vec![resp.meta.videos],
            _ => Vec::new(),
        }
    })
    .await;
    lists.into_iter().next().unwrap_or_default()
}

async fn browse_streams(
    State(state): State<AppState>,
    Path((addon_id, media_type, id)): Path<(String, String, String)>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let addon = find_addon(&state.db, &addon_id)?;
    let resp = state
        .addon_client
        .fetch_streams(&addon.base_url, &media_type, &id)
        .await?;
    Ok(Json(serde_json::to_value(resp).map_err(CoreError::Serde)?))
}

#[derive(Serialize)]
struct CatalogEntry {
    addon_id: String,
    addon_name: String,
    media_type: String,
    catalog_id: String,
    catalog_name: String,
}

async fn list_catalogs(State(state): State<AppState>) -> Result<Json<Vec<CatalogEntry>>, ApiError> {
    let entries = collect_from_addons(state.enabled_addons()?, |addon| {
        let state = &state;
        async move {
            let manifest = state.manifests.get(&addon.manifest_url).await;
            manifest.map_or_else(Vec::new, |m| catalog_entries(&addon, &m))
        }
    })
    .await;
    Ok(Json(entries))
}

fn catalog_entries(addon: &InstalledAddon, manifest: &Manifest) -> Vec<CatalogEntry> {
    manifest
        .catalogs
        .iter()
        .map(|cat| CatalogEntry {
            addon_id: addon.id.clone(),
            addon_name: addon.name.clone(),
            media_type: cat.media_type.clone(),
            catalog_id: cat.id.clone(),
            catalog_name: cat.name.clone().unwrap_or_else(|| cat.id.clone()),
        })
        .collect()
}

#[derive(Deserialize)]
struct GlobalSearchParams {
    q: String,
    #[serde(rename = "type")]
    media_type: Option<String>,
}

#[derive(Serialize)]
struct SearchResultItem {
    addon_id: String,
    id: String,
    #[serde(rename = "type")]
    media_type: String,
    name: String,
    poster: Option<String>,
    background: Option<String>,
    description: Option<String>,
}

async fn search_all_addons(
    State(state): State<AppState>,
    Query(params): Query<GlobalSearchParams>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let query = params.q.trim();
    if query.is_empty() {
        return Ok(Json(serde_json::json!({ "items": [] })));
    }

    let media_type = params.media_type.as_deref().filter(|t| !t.is_empty());
    let mut items = collect_from_addons(state.enabled_addons()?, |addon| {
        search_addon(&state, addon, query, media_type)
    })
    .await;

    let mut seen = std::collections::HashSet::new();
    items.retain(|item| seen.insert((item.media_type.clone(), item.id.clone())));
    Ok(Json(serde_json::json!({ "items": items })))
}

/// Only catalogs declaring `search` are queried: the others ignore the term and
/// return their whole unrelated listing.
async fn search_addon(
    state: &AppState,
    addon: InstalledAddon,
    query: &str,
    media_type: Option<&str>,
) -> Vec<SearchResultItem> {
    let Some(manifest) = state.manifests.get(&addon.manifest_url).await else {
        return Vec::new();
    };
    let searches = manifest
        .catalogs
        .iter()
        .filter(|cat| cat.supports_search())
        .filter(|cat| media_type.map_or(true, |t| cat.media_type == t))
        .map(|cat| {
            state
                .addon_client
                .fetch_catalog(&addon.base_url, &cat.media_type, &cat.id, Some(query))
        });

    join_all(searches)
        .await
        .into_iter()
        .flatten()
        .flat_map(|resp| resp.metas)
        .map(|meta| SearchResultItem {
            addon_id: addon.id.clone(),
            id: meta.id,
            media_type: meta.media_type,
            name: meta.name,
            poster: meta.poster,
            background: meta.background,
            description: meta.description,
        })
        .collect()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AggregatedStreamItem {
    addon_id: String,
    addon_name: String,
    name: Option<String>,
    title: Option<String>,
    url: Option<String>,
    info_hash: Option<String>,
    file_idx: Option<u32>,
}

#[derive(Deserialize)]
struct AlternateIdQuery {
    alt: Option<String>,
}

/// A title or episode, possibly known by a second id from another database.
#[derive(Clone)]
struct MediaRef {
    media_type: String,
    id: String,
    alternate_id: Option<String>,
}

impl MediaRef {
    fn new((media_type, id): (String, String), query: AlternateIdQuery) -> Self {
        Self { media_type, id, alternate_id: query.alt.filter(|alt| !alt.is_empty()) }
    }

    /// `(type, id)` pairs to try, best first. Most addons know anime only as `series`.
    fn candidates(&self) -> Vec<(&str, &str)> {
        let ids = std::iter::once(self.id.as_str()).chain(self.alternate_id.as_deref());
        ids.flat_map(|id| {
            let as_series = (self.media_type == "anime").then_some(("series", id));
            std::iter::once((self.media_type.as_str(), id)).chain(as_series)
        })
        .collect()
    }
}

async fn aggregate_streams(
    State(state): State<AppState>,
    Path(path): Path<(String, String)>,
    Query(query): Query<AlternateIdQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let media = MediaRef::new(path, query);
    let streams = collect_from_addons(state.enabled_addons()?, |addon| {
        addon_streams(&state, addon, &media)
    })
    .await;
    Ok(Json(serde_json::json!({ "streams": streams })))
}

/// Uses the first id the addon understands and has results for.
async fn addon_streams(
    state: &AppState,
    addon: InstalledAddon,
    media: &MediaRef,
) -> Vec<AggregatedStreamItem> {
    for (media_type, id) in media.candidates() {
        if !state.addon_supports(&addon, "stream", media_type, id).await {
            continue;
        }
        let found = state
            .addon_client
            .fetch_streams(&addon.base_url, media_type, id)
            .await;
        match found {
            Ok(resp) if !resp.streams.is_empty() => return tag_streams(&addon, resp.streams),
            _ => continue,
        }
    }
    Vec::new()
}

fn tag_streams(addon: &InstalledAddon, streams: Vec<StreamItem>) -> Vec<AggregatedStreamItem> {
    streams
        .into_iter()
        .map(|s| AggregatedStreamItem {
            addon_id: addon.id.clone(),
            addon_name: addon.name.clone(),
            name: s.name,
            title: s.title,
            url: s.url,
            info_hash: s.info_hash,
            file_idx: s.file_idx,
        })
        .collect()
}

/// Same data as `aggregate_streams`, delivered per addon.
async fn live_streams(
    State(state): State<AppState>,
    Path(path): Path<(String, String)>,
    Query(query): Query<AlternateIdQuery>,
) -> Result<Response, ApiError> {
    let media = MediaRef::new(path, query);
    ndjson_per_addon(state.enabled_addons()?, "streams", move |addon| {
        let (state, media) = (state.clone(), media.clone());
        async move { addon_streams(&state, addon, &media).await }
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AggregatedSubtitleItem {
    addon_name: String,
    id: String,
    url: String,
    lang: String,
}

async fn aggregate_subtitles(
    State(state): State<AppState>,
    Path(path): Path<(String, String)>,
    Query(query): Query<AlternateIdQuery>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let media = MediaRef::new(path, query);
    let subtitles = collect_from_addons(state.enabled_addons()?, |addon| {
        addon_subtitles(&state, addon, &media)
    })
    .await;
    Ok(Json(serde_json::json!({ "subtitles": subtitles })))
}

/// Same data as `aggregate_subtitles`, delivered per addon.
async fn live_subtitles(
    State(state): State<AppState>,
    Path(path): Path<(String, String)>,
    Query(query): Query<AlternateIdQuery>,
) -> Result<Response, ApiError> {
    let media = MediaRef::new(path, query);
    ndjson_per_addon(state.enabled_addons()?, "subtitles", move |addon| {
        let (state, media) = (state.clone(), media.clone());
        async move { addon_subtitles(&state, addon, &media).await }
    })
}

async fn addon_subtitles(
    state: &AppState,
    addon: InstalledAddon,
    media: &MediaRef,
) -> Vec<AggregatedSubtitleItem> {
    for (media_type, id) in media.candidates() {
        if !state.addon_supports(&addon, "subtitles", media_type, id).await {
            continue;
        }
        let found = state
            .addon_client
            .fetch_subtitles(&addon.base_url, media_type, id)
            .await;
        match found {
            Ok(resp) if !resp.subtitles.is_empty() => return tag_subtitles(&addon, resp.subtitles),
            _ => continue,
        }
    }
    Vec::new()
}

fn tag_subtitles(
    addon: &InstalledAddon,
    subtitles: Vec<SubtitleItem>,
) -> Vec<AggregatedSubtitleItem> {
    subtitles
        .into_iter()
        .map(|sub| AggregatedSubtitleItem {
            addon_name: addon.name.clone(),
            id: sub.id,
            url: sub.url,
            lang: sub.lang,
        })
        .collect()
}

#[derive(Deserialize)]
struct ProxyStreamQuery {
    url: String,
}

fn validate_http_url(raw: &str) -> Result<&str, ApiError> {
    let target = raw.trim();
    if target.starts_with("http://") || target.starts_with("https://") {
        Ok(target)
    } else {
        Err(ApiError(CoreError::InvalidUrl(
            "proxy URL must start with http:// or https://".into(),
        )))
    }
}

fn infer_video_content_type(url: &str, upstream_ct: Option<&str>) -> Option<&'static str> {
    let needs_fallback = upstream_ct
        .map(|ct| ct.contains("octet-stream"))
        .unwrap_or(true);
    if !needs_fallback {
        return None;
    }
    let clean = url.split('?').next().unwrap_or(url).to_ascii_lowercase();
    if clean.ends_with(".m3u8") {
        Some("application/vnd.apple.mpegurl")
    } else if clean.ends_with(".webm") {
        Some("video/webm")
    } else {
        Some("video/mp4")
    }
}

/// Proxies remote HTTP/HTTPS streams in chunks with Range support so the
/// browser player avoids CORS issues without buffering media in RAM.
async fn proxy_stream(
    State(state): State<AppState>,
    Query(query): Query<ProxyStreamQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let target = validate_http_url(&query.url)?;

    let mut req = state.media_http.get(target);
    if let Some(range) = headers.get(header::RANGE).and_then(|v| v.to_str().ok()) {
        req = req.header(reqwest::header::RANGE, range);
    }

    let upstream = req.send().await.map_err(CoreError::Http)?;
    // Upstream auth failures must not look like an expired Stream4Fun session (401).
    let status = match StatusCode::from_u16(upstream.status().as_u16()) {
        Ok(StatusCode::UNAUTHORIZED | StatusCode::PROXY_AUTHENTICATION_REQUIRED) => {
            StatusCode::BAD_GATEWAY
        }
        Ok(code) => code,
        Err(_) => StatusCode::OK,
    };
    let mut builder = Response::builder().status(status);

    let upstream_ct = upstream
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);

    if upstream.status().is_success() && hls::is_playlist(upstream.url(), upstream_ct.as_deref()) {
        return proxy_playlist(upstream).await;
    }

    if let Some(fallback_ct) = infer_video_content_type(target, upstream_ct.as_deref()) {
        builder = builder.header(header::CONTENT_TYPE, fallback_ct);
    } else if let Some(ct) = upstream_ct {
        builder = builder.header(header::CONTENT_TYPE, ct);
    }

    for name in [
        header::CONTENT_LENGTH,
        header::CONTENT_RANGE,
        header::ACCEPT_RANGES,
    ] {
        if let Some(val) = upstream.headers().get(name.as_str()) {
            if let Ok(s) = val.to_str() {
                builder = builder.header(name, s);
            }
        }
    }

    let stream = upstream.bytes_stream();
    builder
        .body(Body::from_stream(stream))
        .map_err(|e| ApiError(CoreError::Cast(e.to_string())))
}

/// Playlists are small text files; the cap guards against a video mislabeled as one.
const MAX_PLAYLIST_BYTES: usize = 8 * 1024 * 1024;

async fn proxy_playlist(mut upstream: reqwest::Response) -> Result<Response, ApiError> {
    let base = upstream.url().clone();
    let mut bytes = Vec::new();
    while let Some(chunk) = upstream.chunk().await.map_err(CoreError::Http)? {
        bytes.extend_from_slice(&chunk);
        if bytes.len() > MAX_PLAYLIST_BYTES {
            return Err(ApiError(CoreError::InvalidUrl("HLS playlist is too large".into())));
        }
    }
    let playlist = hls::rewrite_playlist(&String::from_utf8_lossy(&bytes), &base);
    Response::builder()
        .header(header::CONTENT_TYPE, "application/vnd.apple.mpegurl")
        .header(header::CACHE_CONTROL, "no-cache")
        .body(Body::from(playlist))
        .map_err(|e| ApiError(CoreError::Cast(e.to_string())))
}

/// Converts SubRip (.srt) text to WebVTT (.vtt) so HTML5 <track> renders it.
pub fn srt_to_vtt(input: &str) -> String {
    let normalized = input.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    if normalized.trim_start().starts_with("WEBVTT") {
        return normalized;
    }
    let mut out = String::from("WEBVTT\n\n");
    for line in normalized.lines() {
        if line.contains("-->") {
            out.push_str(&line.replace(',', "."));
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    out
}

/// Proxies remote subtitle files (.vtt or .srt) and serves them as text/vtt.
async fn proxy_subtitle(
    State(state): State<AppState>,
    Query(query): Query<ProxyStreamQuery>,
) -> Result<Response, ApiError> {
    let target = validate_http_url(&query.url)?;
    let text = state
        .media_http
        .get(target)
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(CoreError::Http)?
        .error_for_status()
        .map_err(CoreError::Http)?
        .text()
        .await
        .map_err(CoreError::Http)?;

    let vtt = srt_to_vtt(&text);
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/vtt; charset=utf-8")
        .body(Body::from(vtt))
        .map_err(|e| ApiError(CoreError::Cast(e.to_string())))
}

#[derive(Deserialize)]
struct AddWatchlistRequest {
    media_id: String,
    media_type: String,
    title: String,
    preferred_quality: Option<String>,
    /// `false` only saves the title in the list.
    #[serde(default = "default_true")]
    monitor: bool,
    addon_id: Option<String>,
    poster: Option<String>,
    background: Option<String>,
}

async fn list_watchlist(
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let items = state.db.list_watchlist()?;
    Ok(Json(serde_json::to_value(items).map_err(CoreError::Serde)?))
}

async fn add_watchlist(
    State(state): State<AppState>,
    Json(req): Json<AddWatchlistRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if req.media_id.trim().is_empty() || req.title.trim().is_empty() {
        return Err(ApiError(CoreError::InvalidUrl("media_id and title are required".into())));
    }
    let entry = state.monitor.add_watchlist_item(WatchlistEntry {
        id: String::new(),
        media_id: req.media_id,
        media_type: req.media_type,
        title: req.title,
        preferred_quality: req.preferred_quality,
        enabled: req.monitor,
        addon_id: req.addon_id,
        poster: req.poster,
        background: req.background,
    })?;
    Ok(Json(serde_json::to_value(entry).map_err(CoreError::Serde)?))
}

#[derive(Deserialize)]
struct UpdateWatchlistRequest {
    monitor: bool,
}

async fn update_watchlist(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<UpdateWatchlistRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if !state.db.set_watchlist_enabled(&id, req.monitor)? {
        return Err(ApiError(CoreError::NotFound(format!("watchlist item {id}"))));
    }
    Ok(Json(serde_json::json!({ "id": id, "enabled": req.monitor })))
}

async fn delete_watchlist(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let deleted = state.db.delete_watchlist(&id)?;
    Ok(Json(serde_json::json!({ "deleted": deleted })))
}

#[derive(Deserialize, Default)]
struct MonitorRunParams {
    #[serde(default = "default_true")]
    auto_process: bool,
}

fn default_true() -> bool {
    true
}

async fn run_monitor(
    State(state): State<AppState>,
    Query(params): Query<MonitorRunParams>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let report = state.monitor.run_once(params.auto_process).await?;
    Ok(Json(serde_json::to_value(report).map_err(CoreError::Serde)?))
}

async fn list_downloads(
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let list = state.db.list_downloads()?;
    Ok(Json(serde_json::to_value(list).map_err(CoreError::Serde)?))
}

#[derive(Deserialize)]
struct EnqueueDownloadRequest {
    media_id: String,
    title: String,
    source: DownloadSource,
    #[serde(default = "default_true")]
    process_now: bool,
}

async fn enqueue_download(
    State(state): State<AppState>,
    Json(req): Json<EnqueueDownloadRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let task = state
        .downloads
        .enqueue(&req.media_id, &req.title, &req.source)?;
    if req.process_now {
        let done = state.downloads.process_task(&task.id, req.source).await?;
        Ok(Json(serde_json::to_value(done).map_err(CoreError::Serde)?))
    } else {
        Ok(Json(serde_json::to_value(task).map_err(CoreError::Serde)?))
    }
}

#[derive(Deserialize, Serialize)]
struct CastPlayApiRequest {
    protocol: String,
    control_url: String,
    media_url: String,
    title: String,
    subtitle_url: Option<String>,
}

async fn cast_play(
    State(state): State<AppState>,
    Json(req): Json<CastPlayApiRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let target = state
        .cast_targets
        .get(&req.protocol)
        .ok_or_else(|| ApiError(CoreError::NotFound(format!("cast protocol {}", req.protocol))))?;
    target
        .play(
            &req.control_url,
            &CastPlayRequest {
                media_url: req.media_url,
                title: req.title,
                subtitle_url: req.subtitle_url,
            },
        )
        .await?;
    Ok(Json(serde_json::json!({ "status": "playing" })))
}

/// Streams local downloaded media with HTTP Range (`206 Partial Content`) support for TVs.
async fn serve_media(
    State(state): State<AppState>,
    Path(download_id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let task = state
        .db
        .get_download(&download_id)?
        .ok_or_else(|| ApiError(CoreError::NotFound(format!("download {download_id}"))))?;
    let path_str = task
        .local_path
        .ok_or_else(|| ApiError(CoreError::NotFound("media file not ready".into())))?;

    let mut file = tokio::fs::File::open(&path_str)
        .await
        .map_err(CoreError::Io)?;
    let total_len = file.metadata().await.map_err(CoreError::Io)?.len();

    if let Some(range_val) = headers.get(header::RANGE).and_then(|v| v.to_str().ok()) {
        if let Some((start, end)) = parse_byte_range(range_val, total_len) {
            let chunk_len = end - start + 1;
            file.seek(std::io::SeekFrom::Start(start))
                .await
                .map_err(CoreError::Io)?;
            let limited = file.take(chunk_len);
            let stream = ReaderStream::new(limited);
            return Response::builder()
                .status(StatusCode::PARTIAL_CONTENT)
                .header(header::CONTENT_TYPE, "video/mp4")
                .header(header::ACCEPT_RANGES, "bytes")
                .header(header::CONTENT_LENGTH, chunk_len.to_string())
                .header(
                    header::CONTENT_RANGE,
                    format!("bytes {start}-{end}/{total_len}"),
                )
                .body(Body::from_stream(stream))
                .map_err(|e| ApiError(CoreError::Cast(e.to_string())));
        }
    }

    let stream = ReaderStream::new(file);
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "video/mp4")
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, total_len.to_string())
        .body(Body::from_stream(stream))
        .map_err(|e| ApiError(CoreError::Cast(e.to_string())))
}

fn parse_byte_range(header: &str, total_len: u64) -> Option<(u64, u64)> {
    let spec = header.strip_prefix("bytes=")?;
    let (start_s, end_s) = spec.split_once('-')?;
    if total_len == 0 {
        return None;
    }
    let start: u64 = start_s.parse().ok()?;
    let end: u64 = if end_s.is_empty() {
        total_len - 1
    } else {
        end_s.parse::<u64>().ok()?.min(total_len - 1)
    };
    if start <= end && end < total_len {
        Some((start, end))
    } else {
        None
    }
}
