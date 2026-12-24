use super::{civil_date, now_unix, RecommendationSource, Seed, SHELF_SIZE};
use crate::addon::CatalogItem;
use crate::error::CoreResult;
use async_trait::async_trait;
use reqwest::Client;
use serde::Deserialize;
use serde_json::json;
use std::collections::HashSet;

const ANILIST_URL: &str = "https://graphql.anilist.co";
const MEDIA_FIELDS: &str = "id idMal isAdult format bannerImage \
    title { romaji english } coverImage { large }";

/// Anime recommendations from AniList's public GraphQL API (no key required).
pub struct AniListSource {
    http: Client,
    url: String,
}

impl AniListSource {
    pub fn new(http: Client) -> Self {
        Self::with_url(http, ANILIST_URL)
    }

    pub fn with_url(http: Client, url: &str) -> Self {
        Self { http, url: url.to_string() }
    }

    async fn query<T: serde::de::DeserializeOwned>(
        &self,
        query: String,
        variables: serde_json::Value,
    ) -> CoreResult<T> {
        let response = self
            .http
            .post(&self.url)
            .json(&json!({ "query": query, "variables": variables }))
            .send()
            .await?
            .error_for_status()?;
        Ok(response.json::<GraphQlResponse<T>>().await?.data)
    }
}

/// The parts of a user's AniList that matter for recommendations.
#[derive(Debug, Clone, Default)]
pub struct AnimeList {
    pub watching: Vec<CatalogItem>,
    pub planned: Vec<CatalogItem>,
    /// Best rated first; the most recently finished ones when nothing was rated.
    pub favorites: Vec<FavoriteAnime>,
    /// Ids of everything already started, so it is not recommended again.
    pub known_ids: HashSet<String>,
}

#[derive(Debug, Clone)]
pub struct FavoriteAnime {
    pub anilist_id: u64,
    pub name: String,
}

const GOOD_SCORE: f32 = 70.0;
const MAX_FAVORITES: usize = 12;

impl AniListSource {
    /// Fails with a 404 status when the user does not exist or the profile is private.
    pub async fn user_list(&self, username: &str) -> CoreResult<AnimeList> {
        let query = format!(
            "query($user: String) {{ MediaListCollection(userName: $user, type: ANIME) {{ \
               lists {{ entries {{ status score(format: POINT_100) updatedAt \
                 media {{ {MEDIA_FIELDS} }} }} }} }} }}"
        );
        let data: UserListData = self.query(query, json!({ "user": username })).await?;
        let entries = data
            .collection
            .map(|c| c.lists.into_iter().flat_map(|l| l.entries).collect())
            .unwrap_or_default();
        Ok(summarize(entries))
    }
}

fn summarize(mut entries: Vec<ListEntry>) -> AnimeList {
    // Custom lists repeat entries that are also in the regular ones.
    let mut seen = HashSet::new();
    entries.retain(|entry| seen.insert(entry.media.id));
    entries.sort_by_key(|entry| std::cmp::Reverse(entry.updated_at.unwrap_or(0)));

    let mut list = AnimeList { favorites: favorites_of(&entries), ..AnimeList::default() };
    for entry in entries {
        let status = entry.status.unwrap_or_default();
        let Some(item) = entry.media.into_item() else {
            continue;
        };
        match status.as_str() {
            "PLANNING" => list.planned.push(item),
            "CURRENT" | "REPEATING" => {
                list.known_ids.insert(item.id.clone());
                list.watching.push(item);
            }
            _ => {
                list.known_ids.insert(item.id);
            }
        }
    }
    list.watching.truncate(SHELF_SIZE);
    list.planned.truncate(SHELF_SIZE);
    list
}

fn favorites_of(entries: &[ListEntry]) -> Vec<FavoriteAnime> {
    let has_status = |entry: &&ListEntry, wanted: &[&str]| {
        entry.status.as_deref().is_some_and(|status| wanted.contains(&status))
    };
    let mut best: Vec<&ListEntry> = entries
        .iter()
        .filter(|entry| has_status(entry, &["COMPLETED", "CURRENT", "REPEATING"]))
        .filter(|entry| entry.score.unwrap_or(0.0) >= GOOD_SCORE)
        .collect();
    best.sort_by(|a, b| b.score.unwrap_or(0.0).total_cmp(&a.score.unwrap_or(0.0)));
    if best.is_empty() {
        best = entries.iter().filter(|entry| has_status(entry, &["COMPLETED"])).collect();
    }
    best.into_iter()
        .filter(|entry| entry.media.is_adult != Some(true))
        .filter_map(|entry| {
            let title = &entry.media.title;
            let name = title.english.clone().or_else(|| title.romaji.clone())?;
            Some(FavoriteAnime { anilist_id: entry.media.id, name })
        })
        .take(MAX_FAVORITES)
        .collect()
}

#[derive(Deserialize)]
struct UserListData {
    #[serde(rename = "MediaListCollection")]
    collection: Option<ListCollection>,
}

#[derive(Deserialize)]
struct ListCollection {
    lists: Vec<ListGroup>,
}

#[derive(Deserialize)]
struct ListGroup {
    entries: Vec<ListEntry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListEntry {
    status: Option<String>,
    score: Option<f32>,
    updated_at: Option<i64>,
    media: Media,
}

#[derive(Deserialize)]
struct GraphQlResponse<T> {
    data: T,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Media {
    id: u64,
    id_mal: Option<u64>,
    #[serde(default)]
    is_adult: Option<bool>,
    format: Option<String>,
    banner_image: Option<String>,
    title: Title,
    cover_image: Option<Cover>,
}

#[derive(Deserialize)]
struct Title {
    romaji: Option<String>,
    english: Option<String>,
}

#[derive(Deserialize)]
struct Cover {
    large: Option<String>,
}

#[derive(Deserialize)]
struct MediaPage {
    media: Vec<Media>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PopularData {
    trending: MediaPage,
    season: MediaPage,
    season_best: MediaPage,
    coming: MediaPage,
    best: MediaPage,
}

#[derive(Deserialize)]
struct SimilarData {
    #[serde(rename = "Media")]
    media: Option<SimilarMedia>,
}

#[derive(Deserialize)]
struct SimilarMedia {
    recommendations: Recommendations,
}

#[derive(Deserialize)]
struct Recommendations {
    nodes: Vec<RecommendationNode>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecommendationNode {
    media_recommendation: Option<Media>,
}

impl Media {
    fn into_item(self) -> Option<CatalogItem> {
        if self.is_adult == Some(true) {
            return None;
        }
        // MyAnimeList ids are the ones anime metadata addons know best.
        let id = match self.id_mal {
            Some(mal) => format!("mal:{mal}"),
            None => format!("anilist:{}", self.id),
        };
        let is_movie = self.format.as_deref() == Some("MOVIE");
        Some(CatalogItem {
            id,
            media_type: if is_movie { "movie" } else { "series" }.to_string(),
            name: self.title.english.or(self.title.romaji)?,
            poster: self.cover_image.and_then(|c| c.large),
            background: self.banner_image,
            description: None,
            genres: serde_json::Value::Null,
            release_info: None,
            released: serde_json::Value::Null,
        })
    }
}

/// An AniList season: winter (Jan–Mar), spring, summer, fall (Oct–Dec).
#[derive(Debug, Clone, Copy, PartialEq)]
struct AnimeSeason {
    code: &'static str,
    year: i32,
}

/// `(AniList code, Portuguese name, preposition for "Chegando …")`, in calendar order.
const SEASONS: [(&str, &str, &str); 4] = [
    ("WINTER", "inverno", "no"),
    ("SPRING", "primavera", "na"),
    ("SUMMER", "verão", "no"),
    ("FALL", "outono", "no"),
];

impl AnimeSeason {
    fn at(year: i32, month: u32) -> Self {
        let index = (month.clamp(1, 12) as usize - 1) / 3;
        Self { code: SEASONS[index].0, year }
    }

    fn today() -> Self {
        let (year, month, _) = civil_date(now_unix());
        Self::at(year, month)
    }

    fn index(self) -> usize {
        SEASONS.iter().position(|(code, _, _)| *code == self.code).unwrap_or(0)
    }

    fn next(self) -> Self {
        let index = self.index();
        if index == SEASONS.len() - 1 {
            Self { code: SEASONS[0].0, year: self.year + 1 }
        } else {
            Self { code: SEASONS[index + 1].0, year: self.year }
        }
    }

    fn current_heading(self) -> String {
        format!("Temporada de {} {}", SEASONS[self.index()].1, self.year)
    }

    fn coming_heading(self) -> String {
        let (_, name, preposition) = SEASONS[self.index()];
        format!("Chegando {preposition} {name} {}", self.year)
    }
}

fn into_items(media: impl IntoIterator<Item = Media>) -> Vec<CatalogItem> {
    media.into_iter().filter_map(Media::into_item).take(SHELF_SIZE).collect()
}

#[async_trait]
impl RecommendationSource for AniListSource {
    fn name(&self) -> &'static str {
        "AniList"
    }

    fn handles(&self, seed: &Seed) -> bool {
        seed.is_anime
    }

    async fn similar_to(&self, seed: &Seed) -> CoreResult<Vec<CatalogItem>> {
        let query = format!(
            "query($id: Int, $search: String) {{ \
               Media(id: $id, search: $search, type: ANIME, sort: SEARCH_MATCH) {{ \
               recommendations(perPage: 40, sort: RATING_DESC) {{ \
                 nodes {{ mediaRecommendation {{ {MEDIA_FIELDS} }} }} }} }} }}"
        );
        let variables = match seed.anilist_id {
            Some(id) => json!({ "id": id }),
            None => json!({ "search": seed.name }),
        };
        let data: SimilarData = self.query(query, variables).await?;
        let nodes = data.media.map(|m| m.recommendations.nodes).unwrap_or_default();
        Ok(into_items(nodes.into_iter().filter_map(|n| n.media_recommendation)))
    }

    async fn popular(&self) -> CoreResult<Vec<(String, Vec<CatalogItem>)>> {
        let list = |alias: &str, arguments: &str| {
            format!(
                "{alias}: Page(perPage: {SHELF_SIZE}) {{ \
                   media(type: ANIME, isAdult: false, {arguments}) {{ {MEDIA_FIELDS} }} }}"
            )
        };
        let season = AnimeSeason::today();
        let coming = season.next();
        let in_season = |s: AnimeSeason, sort: &str| {
            format!("season: {}, seasonYear: {}, sort: {sort}", s.code, s.year)
        };
        let query = format!(
            "{{ {} {} {} {} {} }}",
            list("trending", "sort: TRENDING_DESC"),
            list("season", &in_season(season, "POPULARITY_DESC")),
            list("seasonBest", &in_season(season, "SCORE_DESC")),
            list("coming", &in_season(coming, "POPULARITY_DESC")),
            list("best", "sort: SCORE_DESC"),
        );
        let data: PopularData = self.query(query, json!({})).await?;
        Ok(vec![
            (season.current_heading(), into_items(data.season.media)),
            ("Melhores da temporada".into(), into_items(data.season_best.media)),
            (coming.coming_heading(), into_items(data.coming.media)),
            ("Animes em alta".into(), into_items(data.trending.media)),
            ("Animes mais bem avaliados".into(), into_items(data.best.media)),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: u64, status: &str, score: f32, updated_at: i64) -> ListEntry {
        serde_json::from_value(json!({
            "status": status, "score": score, "updatedAt": updated_at,
            "media": { "id": id, "idMal": id, "isAdult": false, "format": "TV",
                       "bannerImage": null, "coverImage": null,
                       "title": { "romaji": format!("Anime {id}"), "english": null } }
        }))
        .unwrap()
    }

    #[test]
    fn names_the_current_and_next_anime_season() {
        let fall = AnimeSeason::at(2026, 12);
        assert_eq!((fall.code, fall.year), ("FALL", 2026));
        assert_eq!(fall.current_heading(), "Temporada de outono 2026");
        let winter = fall.next();
        assert_eq!((winter.code, winter.year), ("WINTER", 2027));
        assert_eq!(winter.coming_heading(), "Chegando no inverno 2027");
        assert_eq!(AnimeSeason::at(2027, 4).coming_heading(), "Chegando na primavera 2027");
        assert_eq!(AnimeSeason::at(2027, 3).next().code, "SPRING");
        assert_eq!(AnimeSeason::at(2027, 9).code, "SUMMER");
    }

    #[test]
    fn summarizes_a_user_list() {
        let list = summarize(vec![
            entry(1, "COMPLETED", 75.0, 1),
            entry(2, "COMPLETED", 95.0, 2),
            entry(3, "CURRENT", 0.0, 3),
            entry(4, "PLANNING", 0.0, 4),
            entry(5, "DROPPED", 20.0, 5),
            entry(2, "COMPLETED", 95.0, 2),
        ]);
        let favorites: Vec<_> = list.favorites.iter().map(|f| f.anilist_id).collect();
        assert_eq!(favorites, [2, 1]);
        assert_eq!(list.watching[0].id, "mal:3");
        assert_eq!(list.planned[0].id, "mal:4");
        assert!(list.known_ids.contains("mal:5") && !list.known_ids.contains("mal:4"));
    }

    #[test]
    fn uses_latest_finished_when_nothing_is_rated() {
        let list = summarize(vec![entry(1, "COMPLETED", 0.0, 1), entry(2, "COMPLETED", 0.0, 9)]);
        let favorites: Vec<_> = list.favorites.iter().map(|f| f.anilist_id).collect();
        assert_eq!(favorites, [2, 1]);
    }

    #[test]
    fn converts_media_and_skips_adult_titles() {
        let media: Vec<Media> = serde_json::from_value(json!([
            { "id": 1, "idMal": 34572, "isAdult": false, "format": "TV", "bannerImage": null,
              "title": { "romaji": "Burakku", "english": "Black Clover" },
              "coverImage": { "large": "https://example.com/1.jpg" } },
            { "id": 2, "idMal": null, "isAdult": false, "format": "MOVIE", "bannerImage": null,
              "title": { "romaji": "Filme", "english": null }, "coverImage": null },
            { "id": 3, "idMal": 3, "isAdult": true, "format": "OVA", "bannerImage": null,
              "title": { "romaji": "X", "english": null }, "coverImage": null }
        ]))
        .unwrap();
        let items = into_items(media);
        assert_eq!(items.len(), 2);
        assert_eq!((items[0].id.as_str(), items[0].name.as_str()), ("mal:34572", "Black Clover"));
        assert_eq!((items[1].id.as_str(), items[1].media_type.as_str()), ("anilist:2", "movie"));
    }
}
