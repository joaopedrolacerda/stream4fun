//! Recommendation shelves built from public services and from what the user watched.

mod account;
mod anilist;
mod imdb;
mod tvmaze;

pub use account::AnimeListAccount;
pub use anilist::{AniListSource, AnimeList, FavoriteAnime};
pub use imdb::ImdbSource;
pub use tvmaze::TvMazeSource;

use crate::addon::CatalogItem;
use crate::error::CoreResult;
use async_trait::async_trait;
use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

const CACHE_TTL: Duration = Duration::from_secs(60 * 60);
const SOURCE_TIMEOUT: Duration = Duration::from_secs(10);
pub(crate) const SHELF_SIZE: usize = 30;

pub(crate) const SECONDS_PER_DAY: u64 = 86_400;

pub(crate) fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// `(year, month, day)` of a Unix time in UTC (days-to-civil algorithm by Howard Hinnant).
pub(crate) fn civil_date(unix_seconds: u64) -> (i32, u32, u32) {
    let days = (unix_seconds / SECONDS_PER_DAY) as i64 + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 { month_index + 3 } else { month_index - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year as i32, month as u32, day as u32)
}

/// "YYYY-MM-DD" in UTC.
pub(crate) fn iso_date(unix_seconds: u64) -> String {
    let (year, month, day) = civil_date(unix_seconds);
    format!("{year:04}-{month:02}-{day:02}")
}

/// A title the user played, kept so it can be resumed and used as a recommendation seed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub media_id: String,
    pub media_type: String,
    pub name: String,
    pub addon_id: Option<String>,
    pub poster: Option<String>,
    pub background: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub is_anime: bool,
    /// Label of the last episode played, e.g. "T2:E10".
    #[serde(default)]
    pub last_episode: Option<String>,
}

/// Credits usually start here: from this point on the video counts as watched.
const WATCHED_FRACTION: f64 = 0.93;

/// Where the user stopped in a movie or episode.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WatchProgress {
    pub media_id: String,
    /// In seconds, like `duration`.
    pub position: f64,
    pub duration: f64,
    pub finished: bool,
}

impl WatchProgress {
    /// `None` when the numbers make no sense, as with live streams.
    pub fn new(media_id: &str, position: f64, duration: f64) -> Option<Self> {
        let valid = !media_id.trim().is_empty()
            && position.is_finite()
            && duration.is_finite()
            && position >= 0.0
            && duration > 0.0;
        valid.then(|| Self {
            media_id: media_id.to_string(),
            position: position.min(duration),
            duration,
            finished: position / duration >= WATCHED_FRACTION,
        })
    }
}

/// What recommendations are based on.
#[derive(Debug, Clone)]
pub struct Seed {
    pub name: String,
    pub media_type: String,
    pub genres: Vec<String>,
    pub is_anime: bool,
    /// Exact AniList id, when known; otherwise the title is searched by name.
    pub anilist_id: Option<u64>,
    /// Shelf heading, e.g. "Porque você assistiu X".
    pub heading: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Shelf {
    pub title: String,
    pub source: String,
    pub items: Vec<CatalogItem>,
}

/// A service able to recommend titles. New services are added by implementing this trait.
#[async_trait]
pub trait RecommendationSource: Send + Sync {
    fn name(&self) -> &'static str;
    fn handles(&self, seed: &Seed) -> bool;
    async fn similar_to(&self, seed: &Seed) -> CoreResult<Vec<CatalogItem>>;
    /// `(title, items)` of the shelves that do not depend on the user.
    async fn popular(&self) -> CoreResult<Vec<(String, Vec<CatalogItem>)>>;
}

pub struct RecommendationService {
    sources: Vec<Arc<dyn RecommendationSource>>,
    cache: Mutex<HashMap<String, (Instant, Vec<Shelf>)>>,
}

impl RecommendationService {
    pub fn new(sources: Vec<Arc<dyn RecommendationSource>>) -> Self {
        Self { sources, cache: Mutex::default() }
    }

    /// Personal shelves first, then the popular ones. A failing service is just left out.
    pub async fn shelves(&self, seeds: &[Seed]) -> Vec<Shelf> {
        let personal = seeds.iter().filter_map(|seed| {
            let source = self.sources.iter().find(|source| source.handles(seed))?;
            Some(self.similar(source.as_ref(), seed))
        });
        let popular = self.sources.iter().map(|source| self.popular(source.as_ref()));
        let (personal, popular) = tokio::join!(join_all(personal), join_all(popular));

        let mut shelves: Vec<Shelf> = personal.into_iter().chain(popular).flatten().collect();
        for shelf in &mut shelves {
            shelf.items.retain(|item| seeds.iter().all(|seed| seed.name != item.name));
        }
        shelves.retain(|shelf| !shelf.items.is_empty());
        shelves
    }

    async fn similar(&self, source: &dyn RecommendationSource, seed: &Seed) -> Vec<Shelf> {
        let key = format!("{}:similar:{}:{}", source.name(), seed.media_type, seed.name);
        self.cached(key, async {
            let items = source.similar_to(seed).await?;
            Ok(vec![(seed.heading.clone(), items)])
        }, source.name())
        .await
    }

    async fn popular(&self, source: &dyn RecommendationSource) -> Vec<Shelf> {
        let key = format!("{}:popular", source.name());
        self.cached(key, source.popular(), source.name()).await
    }

    async fn cached(
        &self,
        key: String,
        load: impl std::future::Future<Output = CoreResult<Vec<(String, Vec<CatalogItem>)>>>,
        source: &str,
    ) -> Vec<Shelf> {
        if let Some((loaded_at, shelves)) = self.cache.lock().await.get(&key) {
            if loaded_at.elapsed() < CACHE_TTL {
                return shelves.clone();
            }
        }
        let lists = match tokio::time::timeout(SOURCE_TIMEOUT, load).await {
            Ok(Ok(lists)) => lists,
            Ok(Err(err)) => {
                tracing::warn!(source, error = %err, "recommendation source failed");
                return Vec::new();
            }
            Err(_) => {
                tracing::warn!(source, "recommendation source timed out");
                return Vec::new();
            }
        };
        let shelves: Vec<Shelf> = lists
            .into_iter()
            .filter(|(_, items)| !items.is_empty())
            .map(|(title, items)| Shelf { title, source: source.to_string(), items })
            .collect();
        self.cache.lock().await.insert(key, (Instant::now(), shelves.clone()));
        shelves
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct FakeSource {
        calls: Arc<AtomicUsize>,
    }

    fn item(name: &str) -> CatalogItem {
        serde_json::from_value(serde_json::json!({ "id": name, "type": "series", "name": name }))
            .unwrap()
    }

    #[async_trait]
    impl RecommendationSource for FakeSource {
        fn name(&self) -> &'static str {
            "fake"
        }
        fn handles(&self, seed: &Seed) -> bool {
            seed.is_anime
        }
        async fn similar_to(&self, _seed: &Seed) -> CoreResult<Vec<CatalogItem>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(vec![item("Seen"), item("New")])
        }
        async fn popular(&self) -> CoreResult<Vec<(String, Vec<CatalogItem>)>> {
            Ok(vec![("Popular".into(), vec![item("Hit")])])
        }
    }

    #[test]
    fn converts_unix_time_to_calendar_dates() {
        assert_eq!(civil_date(0), (1970, 1, 1));
        assert_eq!(civil_date(1_771_891_200), (2026, 2, 24));
        assert_eq!(civil_date(1_798_761_599), (2026, 12, 31));
        assert_eq!(civil_date(1_798_761_600), (2027, 1, 1));
        assert_eq!(civil_date(1_835_395_200), (2028, 2, 29));
        assert_eq!(iso_date(1_771_891_200), "2026-02-24");
    }

    #[test]
    fn progress_counts_credits_as_watched_and_rejects_nonsense() {
        assert!(!WatchProgress::new("a", 600.0, 1400.0).unwrap().finished);
        assert!(WatchProgress::new("a", 1330.0, 1400.0).unwrap().finished);
        assert_eq!(WatchProgress::new("a", 1500.0, 1400.0).unwrap().position, 1400.0);
        assert!(WatchProgress::new("a", 1.0, f64::INFINITY).is_none());
        assert!(WatchProgress::new("a", f64::NAN, 10.0).is_none());
        assert!(WatchProgress::new(" ", 1.0, 10.0).is_none());
    }

    #[tokio::test]
    async fn puts_personal_shelves_first_hides_seen_titles_and_caches() {
        let calls = Arc::new(AtomicUsize::new(0));
        let service =
            RecommendationService::new(vec![Arc::new(FakeSource { calls: calls.clone() })]);
        let seed = |is_anime| Seed {
            name: "Seen".into(),
            media_type: "series".into(),
            genres: vec![],
            is_anime,
            anilist_id: None,
            heading: "Because".into(),
        };

        let shelves = service.shelves(&[seed(true)]).await;
        let titles: Vec<_> = shelves.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, ["Because", "Popular"]);
        assert_eq!(shelves[0].items.len(), 1);
        assert_eq!(shelves[0].items[0].name, "New");

        service.shelves(&[seed(true)]).await;
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(service.shelves(&[seed(false)]).await.len(), 1);
    }
}
