use super::{string_list, AddonClient, CatalogDescriptor, CatalogItem};
use crate::recommend::{iso_date, now_unix};
use futures_util::future::join_all;
use std::collections::HashSet;

/// Addons also list music, podcasts and channels, whose genres say nothing about titles.
const VIDEO_TYPES: &[&str] = &["movie", "series", "anime"];

/// Cinemeta's genres in Portuguese; any other genre is shown as the addon wrote it.
pub fn genre_label(genre: &str) -> String {
    let label = match genre {
        "Action" => "ação",
        "Adventure" => "aventura",
        "Animation" => "animação",
        "Biography" => "biografia",
        "Comedy" => "comédia",
        "Crime" => "crime",
        "Documentary" => "documentário",
        "Drama" => "drama",
        "Family" => "família",
        "Fantasy" => "fantasia",
        "History" => "história",
        "Horror" => "terror",
        "Mystery" => "mistério",
        "Romance" => "romance",
        "Sci-Fi" => "ficção científica",
        "Sport" | "Sports" => "esporte",
        "Thriller" => "suspense",
        "War" => "guerra",
        "Western" => "faroeste",
        other => other,
    };
    label.to_string()
}

/// Addons name the same genre in English or in Portuguese.
fn same_genre(a: &str, b: &str) -> bool {
    genre_label(a).to_lowercase() == genre_label(b).to_lowercase()
}

/// Genres offered by the catalogs, without repeats. Catalogs of releases list years in the
/// same field, and those are not genres.
pub fn genre_names(catalogs: &[CatalogDescriptor]) -> Vec<String> {
    let mut seen = HashSet::new();
    catalogs
        .iter()
        .filter(|catalog| catalog.lists_videos())
        .flat_map(CatalogDescriptor::genre_options)
        .filter(|option| !option.is_empty() && !option.bytes().all(|b| b.is_ascii_digit()))
        .filter(|option| seen.insert(*option))
        .map(str::to_string)
        .collect()
}

/// Titles of `genre` in one catalog: its own genre listing or, when it lists by year, the
/// titles of that genre released this year and last year.
pub async fn fetch_genre(
    client: &AddonClient,
    base_url: &str,
    catalog: &CatalogDescriptor,
    genre: &str,
) -> Vec<CatalogItem> {
    let options = catalog.genre_options();
    if let Some(option) = options.iter().find(|option| same_genre(option, genre)) {
        return two_pages(client, base_url, catalog, option).await;
    }
    let this_year: i32 = today()[..4].parse().unwrap_or_default();
    let years = [this_year, this_year - 1].map(|year| year.to_string());
    let releases = years
        .iter()
        .filter(|year| options.contains(&year.as_str()))
        .map(|year| two_pages(client, base_url, catalog, year));
    join_all(releases)
        .await
        .into_iter()
        .flatten()
        .filter(|item| item.has_genre(genre))
        .collect()
}

/// A failing page only leaves its own titles out.
async fn two_pages(
    client: &AddonClient,
    base_url: &str,
    catalog: &CatalogDescriptor,
    option: &str,
) -> Vec<CatalogItem> {
    let page = |skip: usize| {
        client.fetch_catalog_page(base_url, &catalog.media_type, &catalog.id, option, skip)
    };
    let mut items = match page(0).await {
        Ok(first) => first.metas,
        Err(err) => {
            tracing::warn!(catalog = %catalog.id, error = %err, "genre catalog failed");
            return Vec::new();
        }
    };
    if !items.is_empty() && catalog.supports_skip() {
        if let Ok(second) = page(items.len()).await {
            items.extend(second.metas);
        }
    }
    items
}

/// Today as "YYYY-MM-DD" in UTC.
pub fn today() -> String {
    iso_date(now_unix())
}

/// Newest first and undated titles last; what premieres after `today` is dropped.
pub fn newest_first<T>(items: Vec<T>, today: &str, item_of: impl Fn(&T) -> &CatalogItem) -> Vec<T> {
    let mut dated: Vec<(Option<String>, T)> = items
        .into_iter()
        .map(|entry| (release_date(item_of(&entry)), entry))
        .filter(|(date, _)| date.as_deref().map_or(true, |date| date <= today))
        .collect();
    dated.sort_by(|(a, _), (b, _)| b.cmp(a));
    dated.into_iter().map(|(_, entry)| entry).collect()
}

/// "YYYY-MM-DD", or only "YYYY" when the addon gives no full date. Both compare as text.
fn release_date(item: &CatalogItem) -> Option<String> {
    let full = item.released.as_str().and_then(|date| date.get(..10)).filter(|date| is_iso_date(date));
    let year = || {
        item.release_info
            .as_deref()
            .and_then(|info| info.get(..4))
            .filter(|year| year.bytes().all(|b| b.is_ascii_digit()))
    };
    full.or_else(year).map(str::to_string)
}

fn is_iso_date(text: &str) -> bool {
    text.bytes().enumerate().all(|(index, byte)| match index {
        4 | 7 => byte == b'-',
        _ => byte.is_ascii_digit(),
    })
}

impl CatalogDescriptor {
    pub fn lists_videos(&self) -> bool {
        VIDEO_TYPES.contains(&self.media_type.as_str())
    }

    /// Values accepted by the `genre` extra, in the current or in the legacy notation.
    pub fn genre_options(&self) -> Vec<&str> {
        let declared = self.extra.as_array().and_then(|extras| {
            extras.iter().find(|extra| extra["name"] == "genre")
        });
        declared
            .and_then(|extra| string_list(extra.get("options")))
            .or_else(|| string_list(Some(&self.genres)))
            .unwrap_or_default()
    }
}

impl CatalogItem {
    pub fn has_genre(&self, genre: &str) -> bool {
        self.genre_names().iter().any(|own| same_genre(own, genre))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn catalog(extra: serde_json::Value) -> CatalogDescriptor {
        let mut base = json!({ "type": "movie", "id": "top" });
        base.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        serde_json::from_value(base).unwrap()
    }

    #[test]
    fn lists_genres_once_and_without_years() {
        let catalogs = [
            catalog(json!({ "extra": [{ "name": "genre", "options": ["Horror", "Drama"] }] })),
            catalog(json!({ "extra": [{ "name": "genre", "options": ["2026", "2025"] }] })),
            catalog(json!({ "extraSupported": ["genre"], "genres": ["Drama", "Mecha"] })),
            catalog(json!({ "extra": 1, "genres": null })),
            catalog(json!({ "type": "music", "extra": [{ "name": "genre", "options": ["Jazz"] }] })),
        ];
        assert_eq!(genre_names(&catalogs), ["Horror", "Drama", "Mecha"]);
    }

    #[test]
    fn matches_a_genre_in_either_language() {
        let item: CatalogItem = serde_json::from_value(json!({
            "id": "a", "type": "movie", "name": "A", "genres": ["Ação"]
        }))
        .unwrap();
        assert!(item.has_genre("Action"));
        assert!(!item.has_genre("Horror"));
    }

    #[test]
    fn sorts_newest_first_and_drops_unreleased() {
        let item = |id: &str, released: serde_json::Value, info: Option<&str>| -> CatalogItem {
            serde_json::from_value(json!({
                "id": id, "type": "movie", "name": id, "released": released, "releaseInfo": info
            }))
            .unwrap()
        };
        let items = vec![
            item("undated", json!(null), None),
            item("old", json!("1996-12-20T00:00:00.000Z"), Some("1996")),
            item("future", json!("2026-12-25T00:00:00.000Z"), Some("2026")),
            item("next-year", json!(null), Some("2027")),
            item("year-only", json!(null), Some("2025–")),
            item("new", json!("2026-12-19T00:00:00.000Z"), Some("2026")),
            item("malformed", json!("ontem à noite"), Some("2024")),
        ];
        let sorted = newest_first(items, "2026-12-19", |item| item);
        let ids: Vec<_> = sorted.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids, ["new", "year-only", "malformed", "old", "undated"]);
    }
}
