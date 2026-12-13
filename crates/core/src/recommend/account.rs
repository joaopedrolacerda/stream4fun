use super::{AniListSource, AnimeList};
use crate::error::CoreResult;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

const REFRESH_AFTER: Duration = Duration::from_secs(10 * 60);

struct CachedList {
    username: String,
    loaded_at: Instant,
    list: AnimeList,
}

/// Reads the user's public anime list, keeping it for a while between requests.
pub struct AnimeListAccount {
    source: AniListSource,
    cached: Mutex<Option<CachedList>>,
}

impl AnimeListAccount {
    pub fn new(source: AniListSource) -> Self {
        Self { source, cached: Mutex::default() }
    }

    pub async fn list(&self, username: &str) -> CoreResult<AnimeList> {
        let mut cached = self.cached.lock().await;
        if let Some(entry) = cached.as_ref() {
            if entry.username == username && entry.loaded_at.elapsed() < REFRESH_AFTER {
                return Ok(entry.list.clone());
            }
        }
        let list = self.source.user_list(username).await?;
        *cached = Some(CachedList {
            username: username.to_string(),
            loaded_at: Instant::now(),
            list: list.clone(),
        });
        Ok(list)
    }
}
