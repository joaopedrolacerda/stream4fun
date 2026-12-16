use super::{RecommendationSource, Seed, SHELF_SIZE};
use crate::addon::{AddonClient, CatalogItem};
use crate::error::CoreResult;
use async_trait::async_trait;

const POPULAR_CATALOG: &str = "top";
/// Cinemeta catalog filtered by release year, passed as its "genre".
const RELEASES_CATALOG: &str = "year";
/// The first genres describe a title best; more of them only adds noise.
const GENRES_CONSIDERED: usize = 3;

/// Movies and series from an IMDb-based metadata addon (Cinemeta), matched by genre.
pub struct ImdbSource {
    client: AddonClient,
    base_url: String,
}

impl ImdbSource {
    pub fn new(client: AddonClient, base_url: &str) -> Self {
        Self { client, base_url: base_url.to_string() }
    }

    async fn popular_of(&self, media_type: &str) -> CoreResult<Vec<CatalogItem>> {
        let catalog = self
            .client
            .fetch_catalog(&self.base_url, media_type, POPULAR_CATALOG, None)
            .await?;
        Ok(catalog.metas.into_iter().take(SHELF_SIZE).collect())
    }

    /// This year's titles, then last year's, so early January is not empty. A failing
    /// request only leaves its year out: releases must not hide the popular shelves.
    async fn releases_of(&self, media_type: &str, years: &[i32]) -> Vec<CatalogItem> {
        let year_names: Vec<String> = years.iter().map(i32::to_string).collect();
        let requests = year_names.iter().map(|year| {
            self.client.fetch_catalog_by_genre(&self.base_url, media_type, RELEASES_CATALOG, year)
        });
        let mut found = Vec::new();
        for (year, result) in years.iter().zip(futures_util::future::join_all(requests).await) {
            match result {
                Ok(catalog) => found.extend(catalog.metas),
                Err(err) => tracing::warn!(year, error = %err, "releases catalog failed"),
            }
        }
        recent_releases(found, years)
    }
}

/// Titles first released in one of `years`, newest year first; others are dropped, since
/// the year catalog also lists older titles.
fn recent_releases(items: Vec<CatalogItem>, years: &[i32]) -> Vec<CatalogItem> {
    let year_of_item = |item: &CatalogItem| {
        let info = item.release_info.as_deref()?;
        years.iter().position(|year| info.starts_with(&year.to_string()))
    };
    let mut recent: Vec<(usize, CatalogItem)> = Vec::new();
    for item in items {
        let Some(rank) = year_of_item(&item) else { continue };
        if recent.iter().all(|(_, known)| known.id != item.id) {
            recent.push((rank, item));
        }
    }
    recent.sort_by_key(|(rank, _)| *rank);
    recent.into_iter().map(|(_, item)| item).take(SHELF_SIZE).collect()
}

/// Gregorian year of a Unix time, in UTC (days-to-civil algorithm by Howard Hinnant).
fn year_of(unix_seconds: u64) -> i32 {
    let days = (unix_seconds / 86_400) as i64 + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let year = year_of_era + era * 400 + i64::from(month_index >= 10);
    year as i32
}

fn current_year() -> i32 {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    year_of(seconds)
}

/// Titles sharing more genres come first; ties keep the order of popularity.
fn rank_by_shared_genres(items: Vec<CatalogItem>, genres: &[String]) -> Vec<CatalogItem> {
    let shared = |item: &CatalogItem| {
        let own = item.genre_names();
        genres.iter().filter(|g| own.contains(&g.as_str())).count()
    };
    let mut ranked = items;
    ranked.sort_by_key(|item| std::cmp::Reverse(shared(item)));
    ranked.truncate(SHELF_SIZE);
    ranked
}

#[async_trait]
impl RecommendationSource for ImdbSource {
    fn name(&self) -> &'static str {
        "IMDb"
    }

    fn handles(&self, seed: &Seed) -> bool {
        !seed.is_anime
            && !seed.genres.is_empty()
            && matches!(seed.media_type.as_str(), "movie" | "series")
    }

    async fn similar_to(&self, seed: &Seed) -> CoreResult<Vec<CatalogItem>> {
        let genres: Vec<String> = seed.genres.iter().take(GENRES_CONSIDERED).cloned().collect();
        let mut found: Vec<CatalogItem> = Vec::new();
        for genre in &genres {
            let catalog = self
                .client
                .fetch_catalog_by_genre(&self.base_url, &seed.media_type, POPULAR_CATALOG, genre)
                .await?;
            for item in catalog.metas {
                if found.iter().all(|known| known.id != item.id) {
                    found.push(item);
                }
            }
        }
        Ok(rank_by_shared_genres(found, &genres))
    }

    async fn popular(&self) -> CoreResult<Vec<(String, Vec<CatalogItem>)>> {
        let this_year = current_year();
        let years = [this_year, this_year - 1];
        let (popular, new_series, new_movies) = tokio::join!(
            async { tokio::try_join!(self.popular_of("series"), self.popular_of("movie")) },
            self.releases_of("series", &years),
            self.releases_of("movie", &years),
        );
        let (series, movies) = popular?;
        Ok(vec![
            ("Séries populares".into(), series),
            ("Filmes populares".into(), movies),
            ("Lançamentos em séries".into(), new_series),
            ("Lançamentos em filmes".into(), new_movies),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranks_titles_sharing_more_genres_first() {
        let item = |name: &str, genres: &[&str]| -> CatalogItem {
            serde_json::from_value(serde_json::json!({
                "id": name, "type": "series", "name": name, "genres": genres
            }))
            .unwrap()
        };
        let ranked = rank_by_shared_genres(
            vec![item("one", &["Drama"]), item("two", &["Drama", "Fantasy"]), item("none", &[])],
            &["Drama".into(), "Fantasy".into()],
        );
        let names: Vec<_> = ranked.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["two", "one", "none"]);
    }

    #[test]
    fn year_of_converts_unix_time() {
        assert_eq!(year_of(0), 1970);
        assert_eq!(year_of(1_798_761_599), 2026);
        assert_eq!(year_of(1_798_761_600), 2027);
    }

    #[test]
    fn keeps_only_recent_releases_newest_year_first() {
        let item = |name: &str, release: Option<&str>| -> CatalogItem {
            serde_json::from_value(serde_json::json!({
                "id": name, "type": "movie", "name": name, "releaseInfo": release
            }))
            .unwrap()
        };
        let items = vec![
            item("2025", Some("2025")),
            item("1993", Some("1993")),
            item("2026–", Some("2026–")),
            item("none", None),
            item("2026", Some("2026")),
            item("2026–", Some("2026–")),
        ];
        let recent = recent_releases(items, &[2026, 2025]);
        let names: Vec<_> = recent.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["2026–", "2026", "2025"]);
    }
}
