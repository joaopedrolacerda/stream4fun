use crate::addon::{AddonClient, StreamItem};
use crate::db::Database;
use crate::download::{DownloadManager, DownloadSource, DownloadTask};
use crate::error::CoreResult;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tracing::warn;
use uuid::Uuid;

/// A title in the user's list. Saving and monitoring are independent: only `enabled` entries
/// are looked up by the monitor.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WatchlistEntry {
    pub id: String,
    pub media_id: String,
    pub media_type: String,
    pub title: String,
    pub preferred_quality: Option<String>,
    pub enabled: bool,
    pub addon_id: Option<String>,
    pub poster: Option<String>,
    pub background: Option<String>,
}

impl WatchlistEntry {
    /// The id names a series as a whole (`tt1`, `kitsu:1`), not one episode (`tt1:2:3`).
    pub fn is_whole_series(&self) -> bool {
        let title_parts = if self.media_id.starts_with("tt") { 1 } else { 2 };
        self.media_type != "movie" && self.media_id.split(':').count() <= title_parts
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitorRunReport {
    pub checked_items: usize,
    pub enqueued_downloads: Vec<DownloadTask>,
}

/// Open/Closed stream filter: new filtering/scoring rules can be added
/// without changing `MonitorService`.
pub trait StreamFilter: Send + Sync {
    fn score(&self, stream: &StreamItem, entry: &WatchlistEntry) -> i32;
}

/// Prefers streams matching the user's preferred quality (e.g. "1080p", "4k").
pub struct QualityPreferenceFilter;

impl StreamFilter for QualityPreferenceFilter {
    fn score(&self, stream: &StreamItem, entry: &WatchlistEntry) -> i32 {
        let Some(pref) = &entry.preferred_quality else {
            return 0;
        };
        let pref_lower = pref.to_lowercase();
        let text = format!(
            "{} {}",
            stream.name.as_deref().unwrap_or_default(),
            stream.title.as_deref().unwrap_or_default()
        )
        .to_lowercase();

        if text.contains(&pref_lower) {
            50
        } else {
            0
        }
    }
}

/// Prefers direct HTTP/HTTPS streams over magnet/torrent hashes when available.
pub struct DirectHttpPreferredFilter;

impl StreamFilter for DirectHttpPreferredFilter {
    fn score(&self, stream: &StreamItem, _entry: &WatchlistEntry) -> i32 {
        if stream.url.is_some() {
            20
        } else if stream.info_hash.is_some() {
            5
        } else {
            -100
        }
    }
}

/// Periodically checks watchlist items against enabled addons, deduplicates,
/// and enqueues matching downloads.
pub struct MonitorService {
    addon_client: AddonClient,
    db: Database,
    downloads: DownloadManager,
    filters: Vec<Arc<dyn StreamFilter>>,
}

impl MonitorService {
    pub fn new(
        addon_client: AddonClient,
        db: Database,
        downloads: DownloadManager,
        filters: Vec<Arc<dyn StreamFilter>>,
    ) -> Self {
        Self {
            addon_client,
            db,
            downloads,
            filters,
        }
    }

    /// Adds the title or updates it when already in the list. The entry's id is assigned here.
    pub fn add_watchlist_item(&self, entry: WatchlistEntry) -> CoreResult<WatchlistEntry> {
        let entry = WatchlistEntry { id: Uuid::new_v4().to_string(), ..entry };
        self.db.insert_watchlist(&entry)?;
        let saved = self.db.list_watchlist()?.into_iter().find(|e| e.media_id == entry.media_id);
        Ok(saved.unwrap_or(entry))
    }

    pub fn select_best_stream<'a>(
        &self,
        streams: &'a [StreamItem],
        entry: &WatchlistEntry,
    ) -> Option<&'a StreamItem> {
        streams
            .iter()
            .filter(|s| s.url.is_some() || s.info_hash.is_some())
            .max_by_key(|s| self.filters.iter().map(|f| f.score(s, entry)).sum::<i32>())
    }

    fn to_download_source(stream: &StreamItem) -> Option<DownloadSource> {
        if let Some(url) = &stream.url {
            return Some(DownloadSource::Http { url: url.clone() });
        }
        stream.info_hash.as_ref().map(|hash| DownloadSource::Torrent {
            magnet_or_hash: hash.clone(),
            file_idx: stream.file_idx,
        })
    }

    /// Runs one monitoring pass over all enabled watchlist items. Whole series are left out:
    /// without an episode, addons would return an arbitrary one.
    pub async fn run_once(&self, auto_process: bool) -> CoreResult<MonitorRunReport> {
        let watchlist = self.db.list_watchlist()?;
        let addons = self.db.list_addons()?;
        let mut enqueued = Vec::new();
        let mut checked = 0;

        for entry in watchlist.into_iter().filter(|w| w.enabled && !w.is_whole_series()) {
            checked += 1;
            if self.db.has_active_or_completed_download(&entry.media_id)? {
                continue;
            }

            let mut candidate_streams = Vec::new();
            for addon in addons.iter().filter(|a| a.enabled) {
                match self
                    .addon_client
                    .fetch_streams(&addon.base_url, &entry.media_type, &entry.media_id)
                    .await
                {
                    Ok(resp) => candidate_streams.extend(resp.streams),
                    Err(err) => {
                        warn!(addon = %addon.name, error = %err, "addon stream fetch failed");
                    }
                }
            }

            let Some(best) = self.select_best_stream(&candidate_streams, &entry) else {
                continue;
            };
            let Some(source) = Self::to_download_source(best) else {
                continue;
            };

            let task = self.downloads.enqueue(&entry.media_id, &entry.title, &source)?;
            if auto_process {
                let completed = self.downloads.process_task(&task.id, source).await?;
                enqueued.push(completed);
            } else {
                enqueued.push(task);
            }
        }

        Ok(MonitorRunReport {
            checked_items: checked,
            enqueued_downloads: enqueued,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_series_from_episodes() {
        let entry = |media_type: &str, media_id: &str| WatchlistEntry {
            media_type: media_type.into(),
            media_id: media_id.into(),
            ..WatchlistEntry::default()
        };
        assert!(entry("series", "tt1").is_whole_series());
        assert!(entry("anime", "kitsu:1").is_whole_series());
        assert!(!entry("series", "tt1:1:2").is_whole_series());
        assert!(!entry("series", "kitsu:1:2").is_whole_series());
        assert!(!entry("movie", "tt1").is_whole_series());
    }

    #[test]
    fn prefers_matching_quality_and_http_stream() {
        let filters: Vec<Arc<dyn StreamFilter>> = vec![
            Arc::new(QualityPreferenceFilter),
            Arc::new(DirectHttpPreferredFilter),
        ];
        let entry = WatchlistEntry {
            id: "1".into(),
            media_id: "tt123".into(),
            media_type: "movie".into(),
            title: "Sample Movie".into(),
            preferred_quality: Some("1080p".into()),
            enabled: true,
            ..WatchlistEntry::default()
        };
        let streams = vec![
            StreamItem {
                name: Some("720p".into()),
                title: Some("720p torrent".into()),
                url: None,
                info_hash: Some("abc".into()),
                file_idx: None,
            },
            StreamItem {
                name: Some("1080p".into()),
                title: Some("1080p Direct".into()),
                url: Some("http://localhost/video.mp4".into()),
                info_hash: None,
                file_idx: None,
            },
        ];

        let best = streams
            .iter()
            .max_by_key(|s| filters.iter().map(|f| f.score(s, &entry)).sum::<i32>())
            .unwrap();
        assert_eq!(best.url.as_deref(), Some("http://localhost/video.mp4"));
    }
}
