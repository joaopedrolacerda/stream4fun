use super::{iso_date, now_unix, RecommendationSource, Seed, SECONDS_PER_DAY, SHELF_SIZE};
use crate::addon::CatalogItem;
use crate::error::CoreResult;
use async_trait::async_trait;
use futures_util::future::join_all;
use reqwest::Client;
use serde::Deserialize;

const TVMAZE_URL: &str = "https://api.tvmaze.com";
/// 7 days × 2 schedules = 14 requests, under TVmaze's limit of 20 every 10 seconds.
const DAYS_BACK: u64 = 7;
/// The global streaming schedule is mostly local programming; these cover what users here watch.
const LANGUAGES: &[&str] = &["English", "Portuguese", "Japanese", "Korean", "Spanish"];
/// Live and daily formats fill the schedule every day and are not series to recommend.
const SKIPPED_TYPES: &[&str] =
    &["News", "Talk Show", "Game Show", "Sports", "Variety", "Award Show", "Panel Show"];

/// Series with new episodes and premieres, from TVmaze's public schedule (no key required).
pub struct TvMazeSource {
    http: Client,
    url: String,
}

impl TvMazeSource {
    pub fn new(http: Client) -> Self {
        Self::with_url(http, TVMAZE_URL)
    }

    pub fn with_url(http: Client, url: &str) -> Self {
        Self { http, url: url.trim_end_matches('/').to_string() }
    }

    /// A day that fails is only left out.
    async fn schedule(&self, path: String) -> Vec<ScheduledEpisode> {
        let response = async {
            self.http.get(format!("{}{path}", self.url)).send().await?.error_for_status()?.json().await
        };
        match response.await {
            Ok(entries) => entries,
            Err(err) => {
                let err: reqwest::Error = err;
                tracing::warn!(path, error = %err, "TVmaze schedule failed");
                Vec::new()
            }
        }
    }
}

#[derive(Deserialize)]
struct ScheduledEpisode {
    season: Option<u32>,
    number: Option<u32>,
    show: Option<Show>,
    #[serde(rename = "_embedded")]
    embedded: Option<Embedded>,
}

impl ScheduledEpisode {
    fn into_show(self) -> Option<(Show, bool)> {
        let premiere = self.season == Some(1) && self.number == Some(1);
        self.show.or(self.embedded.and_then(|e| e.show)).map(|show| (show, premiere))
    }
}

#[derive(Deserialize)]
struct Embedded {
    show: Option<Show>,
}

#[derive(Deserialize)]
struct Show {
    name: String,
    #[serde(rename = "type")]
    kind: Option<String>,
    language: Option<String>,
    #[serde(default)]
    weight: u32,
    rating: Option<Rating>,
    externals: Option<Externals>,
    image: Option<Image>,
    summary: Option<String>,
}

#[derive(Deserialize)]
struct Rating {
    average: Option<f32>,
}

#[derive(Deserialize)]
struct Externals {
    imdb: Option<String>,
}

#[derive(Deserialize)]
struct Image {
    medium: Option<String>,
    original: Option<String>,
}

impl Show {
    fn worth_recommending(&self) -> bool {
        let language_ok = self.language.as_deref().is_some_and(|l| LANGUAGES.contains(&l));
        let kind_ok = !self.kind.as_deref().is_some_and(|k| SKIPPED_TYPES.contains(&k));
        language_ok && kind_ok && self.imdb_id().is_some()
    }

    fn imdb_id(&self) -> Option<&str> {
        let id = self.externals.as_ref()?.imdb.as_deref()?;
        id.starts_with("tt").then_some(id)
    }

    fn score(&self) -> (u32, i32) {
        let rating = self.rating.as_ref().and_then(|r| r.average).unwrap_or(0.0);
        (self.weight, (rating * 10.0) as i32)
    }

    fn into_item(self) -> CatalogItem {
        let id = self.imdb_id().unwrap_or_default().to_string();
        let image = self.image.and_then(|i| i.original.or(i.medium));
        CatalogItem {
            id,
            media_type: "series".into(),
            name: self.name,
            poster: image,
            background: None,
            description: self.summary.as_deref().map(strip_html).filter(|text| !text.is_empty()),
            genres: serde_json::Value::Null,
            release_info: None,
            released: serde_json::Value::Null,
        }
    }
}

fn strip_html(html: &str) -> String {
    let mut text = String::with_capacity(html.len());
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => text.push(c),
            _ => {}
        }
    }
    text.trim().to_string()
}

/// `(new episodes, premieres)`: each series once, most popular first.
fn shelves_from(entries: Vec<ScheduledEpisode>) -> (Vec<CatalogItem>, Vec<CatalogItem>) {
    let mut shows: Vec<(Show, bool)> = Vec::new();
    for (show, premiere) in entries.into_iter().filter_map(ScheduledEpisode::into_show) {
        if !show.worth_recommending() {
            continue;
        }
        match shows.iter_mut().find(|(known, _)| known.imdb_id() == show.imdb_id()) {
            Some((_, known_premiere)) => *known_premiere |= premiere,
            None => shows.push((show, premiere)),
        }
    }
    shows.sort_by_key(|(show, _)| std::cmp::Reverse(show.score()));
    let premiere_ids: Vec<String> = shows
        .iter()
        .filter(|(_, premiere)| *premiere)
        .filter_map(|(show, _)| show.imdb_id().map(str::to_string))
        .collect();
    let new_episodes: Vec<CatalogItem> = shows.into_iter().map(|(show, _)| show.into_item()).collect();
    let premieres = new_episodes
        .iter()
        .filter(|item| premiere_ids.contains(&item.id))
        .take(SHELF_SIZE)
        .cloned()
        .collect();
    (new_episodes.into_iter().take(SHELF_SIZE).collect(), premieres)
}

#[async_trait]
impl RecommendationSource for TvMazeSource {
    fn name(&self) -> &'static str {
        "TVmaze"
    }

    fn handles(&self, _seed: &Seed) -> bool {
        false
    }

    async fn similar_to(&self, _seed: &Seed) -> CoreResult<Vec<CatalogItem>> {
        Ok(Vec::new())
    }

    async fn popular(&self) -> CoreResult<Vec<(String, Vec<CatalogItem>)>> {
        let now = now_unix();
        let days = (0..DAYS_BACK).map(|back| iso_date(now - back * SECONDS_PER_DAY));
        let requests = days.flat_map(|date| {
            [format!("/schedule?country=US&date={date}"), format!("/schedule/web?date={date}")]
        });
        let entries = join_all(requests.map(|path| self.schedule(path))).await;
        let (new_episodes, premieres) = shelves_from(entries.into_iter().flatten().collect());
        Ok(vec![
            ("Novos episódios esta semana".into(), new_episodes),
            ("Estreias de séries".into(), premieres),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry(imdb: Option<&str>, language: &str, kind: &str, weight: u32, season: u32, number: u32) -> serde_json::Value {
        json!({
            "season": season, "number": number,
            "show": {
                "name": format!("Show {}", imdb.unwrap_or("none")), "type": kind, "language": language,
                "weight": weight, "rating": { "average": 7.5 },
                "externals": { "imdb": imdb },
                "image": { "medium": "https://img/m.jpg", "original": "https://img/o.jpg" },
                "summary": "<p>Uma <b>série</b> boa.</p>"
            }
        })
    }

    #[test]
    fn keeps_popular_series_in_known_languages_once() {
        // The streaming schedule nests the show under "_embedded".
        let streaming = json!({
            "season": 1, "number": 1,
            "_embedded": { "show": {
                "name": "Nova", "type": "Reality", "language": "Portuguese", "weight": 70,
                "rating": { "average": null }, "externals": { "imdb": "tt5" },
                "image": null, "summary": null
            } }
        });
        let entries: Vec<ScheduledEpisode> = serde_json::from_value(json!([
            entry(Some("tt1"), "English", "Scripted", 90, 2, 3),
            entry(Some("tt2"), "English", "Scripted", 50, 1, 1),
            entry(Some("tt3"), "Chinese", "Scripted", 99, 1, 1),
            entry(Some("tt4"), "English", "News", 100, 5, 1),
            entry(None, "English", "Scripted", 95, 1, 1),
            entry(Some("tt1"), "English", "Scripted", 90, 2, 4),
            streaming,
        ]))
        .unwrap();

        let (new_episodes, premieres) = shelves_from(entries);
        let ids = |items: &[CatalogItem]| items.iter().map(|i| i.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&new_episodes), ["tt1", "tt5", "tt2"]);
        assert_eq!(ids(&premieres), ["tt5", "tt2"]);
        assert_eq!(new_episodes[0].media_type, "series");
        assert_eq!(new_episodes[0].poster.as_deref(), Some("https://img/o.jpg"));
        assert_eq!(new_episodes[0].description.as_deref(), Some("Uma série boa."));
        assert_eq!(new_episodes[1].poster, None);
    }
}
