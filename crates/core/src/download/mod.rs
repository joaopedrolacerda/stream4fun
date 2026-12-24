pub mod hls;

use crate::db::Database;
use crate::error::{CoreError, CoreResult};
use async_trait::async_trait;
use futures_util::StreamExt;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::AsyncWriteExt;
use tokio::sync::Semaphore;
use uuid::Uuid;

/// The others wait in the queue, so many downloads do not starve each other or playback.
const SIMULTANEOUS_DOWNLOADS: usize = 2;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DownloadStatus {
    Queued,
    Downloading,
    Completed,
    Failed,
}

impl DownloadStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Downloading => "downloading",
            Self::Completed => "completed",
            Self::Failed => "failed",
        }
    }

    pub fn from_str(value: &str) -> Self {
        match value {
            "downloading" => Self::Downloading,
            "completed" => Self::Completed,
            "failed" => Self::Failed,
            _ => Self::Queued,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DownloadSource {
    Http { url: String },
    Torrent { magnet_or_hash: String, file_idx: Option<u32> },
    External { client: String, uri: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadTask {
    pub id: String,
    pub media_id: String,
    pub title: String,
    pub source_url: String,
    pub engine: String,
    pub status: DownloadStatus,
    pub progress_bytes: u64,
    pub total_bytes: Option<u64>,
    pub local_path: Option<String>,
    pub error_message: Option<String>,
}

/// Open/Closed download engine abstraction: new engines can be plugged in
/// without modifying the `DownloadManager` orchestrator.
#[async_trait]
pub trait DownloadEngine: Send + Sync {
    fn name(&self) -> &'static str;
    fn supports(&self, source: &DownloadSource) -> bool;
    async fn execute(
        &self,
        task_id: &str,
        title: &str,
        source: &DownloadSource,
        dest_dir: &Path,
        db: &Database,
    ) -> CoreResult<PathBuf>;
}

/// Streams HTTP/HTTPS media directly to disk in chunks (low RAM footprint).
pub struct HttpDownloadEngine {
    http: Client,
}

impl HttpDownloadEngine {
    pub fn new() -> CoreResult<Self> {
        let http = Client::builder().user_agent(concat!("Stream4Fun/", env!("CARGO_PKG_VERSION"))).build()?;
        Ok(Self { http })
    }

    fn sanitize_filename(title: &str, url: &str) -> String {
        let clean: String = title
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
            .collect();
        let ext = url
            .split('?')
            .next()
            .and_then(|u| Path::new(u).extension())
            .and_then(|e| e.to_str())
            .filter(|e| e.len() <= 5)
            .unwrap_or("mp4");
        format!("{clean}.{ext}")
    }
}

#[async_trait]
impl DownloadEngine for HttpDownloadEngine {
    fn name(&self) -> &'static str {
        "http"
    }

    fn supports(&self, source: &DownloadSource) -> bool {
        matches!(source, DownloadSource::Http { .. })
    }

    async fn execute(
        &self,
        task_id: &str,
        title: &str,
        source: &DownloadSource,
        dest_dir: &Path,
        db: &Database,
    ) -> CoreResult<PathBuf> {
        let DownloadSource::Http { url } = source else {
            return Err(CoreError::Download("unsupported source for HTTP engine".into()));
        };

        tokio::fs::create_dir_all(dest_dir).await?;
        let filename = format!("{}_{}", task_id, Self::sanitize_filename(title, url));
        let dest_path = dest_dir.join(filename);

        let response = self.http.get(url).send().await?.error_for_status()?;
        let content_type = response.headers().get("content-type").and_then(|v| v.to_str().ok());
        if hls::is_playlist(response.url(), content_type) {
            return hls::download(&self.http, response, &dest_path, task_id, db).await;
        }
        let total_bytes = response.content_length();
        let mut file = tokio::fs::File::create(&dest_path).await?;
        let mut stream = response.bytes_stream();
        let mut downloaded: u64 = 0;

        while let Some(chunk) = stream.next().await {
            let bytes = chunk?;
            file.write_all(&bytes).await?;
            downloaded += bytes.len() as u64;
            db.update_download_progress(task_id, downloaded, total_bytes)?;
        }
        file.flush().await?;
        Ok(dest_path)
    }
}

/// Adapter for external download managers (qBittorrent WebUI / Aria2 JSON-RPC).
pub struct ExternalRpcEngine {
    http: Client,
    aria2_rpc_url: Option<String>,
}

impl ExternalRpcEngine {
    pub fn new(aria2_rpc_url: Option<String>) -> CoreResult<Self> {
        Ok(Self {
            http: Client::new(),
            aria2_rpc_url,
        })
    }
}

#[async_trait]
impl DownloadEngine for ExternalRpcEngine {
    fn name(&self) -> &'static str {
        "external_rpc"
    }

    fn supports(&self, source: &DownloadSource) -> bool {
        matches!(source, DownloadSource::External { .. })
    }

    async fn execute(
        &self,
        _task_id: &str,
        _title: &str,
        source: &DownloadSource,
        _dest_dir: &Path,
        _db: &Database,
    ) -> CoreResult<PathBuf> {
        let DownloadSource::External { client, uri } = source else {
            return Err(CoreError::Download("unsupported source for ExternalRpcEngine".into()));
        };
        let rpc_url = self.aria2_rpc_url.as_deref().ok_or_else(|| {
            CoreError::Download(format!("external client '{client}' is not configured"))
        })?;

        let payload = serde_json::json!({
            "jsonrpc": "2.0",
            "id": Uuid::new_v4().to_string(),
            "method": "aria2.addUri",
            "params": [[uri]]
        });
        self.http
            .post(rpc_url)
            .json(&payload)
            .send()
            .await?
            .error_for_status()?;

        Ok(PathBuf::from(uri))
    }
}

/// Orchestrates downloads across registered `DownloadEngine` implementations.
#[derive(Clone)]
pub struct DownloadManager {
    engines: Vec<Arc<dyn DownloadEngine>>,
    dest_dir: PathBuf,
    db: Database,
    slots: Arc<Semaphore>,
}

impl DownloadManager {
    pub fn new(dest_dir: PathBuf, db: Database, engines: Vec<Arc<dyn DownloadEngine>>) -> Self {
        Self {
            engines,
            dest_dir,
            db,
            slots: Arc::new(Semaphore::new(SIMULTANEOUS_DOWNLOADS)),
        }
    }

    pub fn enqueue(&self, media_id: &str, title: &str, source: &DownloadSource) -> CoreResult<DownloadTask> {
        let engine = self
            .engines
            .iter()
            .find(|e| e.supports(source))
            .ok_or_else(|| CoreError::Download("no registered engine supports this source".into()))?;

        let source_url = match source {
            DownloadSource::Http { url } => url.clone(),
            DownloadSource::Torrent { magnet_or_hash, .. } => magnet_or_hash.clone(),
            DownloadSource::External { uri, .. } => uri.clone(),
        };

        let task = DownloadTask {
            id: Uuid::new_v4().to_string(),
            media_id: media_id.to_string(),
            title: title.to_string(),
            source_url,
            engine: engine.name().to_string(),
            status: DownloadStatus::Queued,
            progress_bytes: 0,
            total_bytes: None,
            local_path: None,
            error_message: None,
        };
        self.db.insert_download(&task)?;
        Ok(task)
    }

    /// Runs the task without tying it to the request that asked for it. The outcome is kept
    /// in the database.
    pub fn process_in_background(&self, task_id: String, source: DownloadSource) {
        let manager = self.clone();
        tokio::spawn(async move {
            if let Err(err) = manager.process_task(&task_id, source).await {
                tracing::warn!(task_id, error = %err, "download failed");
            }
        });
    }

    pub async fn process_task(&self, task_id: &str, source: DownloadSource) -> CoreResult<DownloadTask> {
        let task = self
            .db
            .get_download(task_id)?
            .ok_or_else(|| CoreError::NotFound(format!("download {task_id}")))?;

        let engine = self
            .engines
            .iter()
            .find(|e| e.supports(&source))
            .ok_or_else(|| CoreError::Download("no registered engine supports this source".into()))?;

        let _slot = self
            .slots
            .acquire()
            .await
            .map_err(|_| CoreError::Download("download queue is closed".into()))?;
        self.db
            .update_download_status(task_id, DownloadStatus::Downloading, None, None)?;

        match engine
            .execute(task_id, &task.title, &source, &self.dest_dir, &self.db)
            .await
        {
            Ok(path) => {
                let path_str = path.to_string_lossy().to_string();
                self.db.update_download_status(
                    task_id,
                    DownloadStatus::Completed,
                    Some(&path_str),
                    None,
                )?;
                self.db
                    .get_download(task_id)?
                    .ok_or_else(|| CoreError::NotFound(task_id.to_string()))
            }
            Err(err) => {
                let msg = err.to_string();
                self.db.update_download_status(
                    task_id,
                    DownloadStatus::Failed,
                    None,
                    Some(&msg),
                )?;
                Err(err)
            }
        }
    }
}
