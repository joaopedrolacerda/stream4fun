use crate::{ApiError, AppState};
use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};
use stream4fun_core::{
    addon::{CatalogItem, InstalledAddon},
    error::CoreError,
    monitor::WatchlistEntry,
    recommend::{AnimeList, FavoriteAnime, HistoryEntry, Seed, Shelf, WatchProgress},
};

const HISTORY_SHELF_SIZE: u32 = 20;
const MAX_SEEDS: usize = 8;
/// Keeps room for both recent plays and favorites among the seeds.
const SEEDS_PER_ORIGIN: usize = 4;
const MAX_GENRE_SHELVES: usize = 3;
const ANILIST_USER_SETTING: &str = "anilist_user";
const SECONDS_PER_DAY: u64 = 24 * 60 * 60;
const ANIME_ID_PREFIXES: &[&str] = &["kitsu:", "mal:", "anilist:", "anidb:"];

/// A title together with the installed addon able to open it.
#[derive(Serialize)]
struct OpenableItem {
    #[serde(flatten)]
    item: CatalogItem,
    addon_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_episode: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct OpenableShelf {
    title: String,
    source: String,
    items: Vec<OpenableItem>,
}

#[derive(Serialize)]
pub(crate) struct RecommendationsResponse {
    has_history: bool,
    anilist_user: Option<String>,
    /// The account is connected but its list could not be read right now.
    anilist_unavailable: bool,
    shelves: Vec<OpenableShelf>,
}

pub(crate) async fn list(
    State(state): State<AppState>,
) -> Result<Json<RecommendationsResponse>, ApiError> {
    let history = state.db.list_history(HISTORY_SHELF_SIZE)?;
    let anilist_user = state.db.get_setting(ANILIST_USER_SETTING)?;
    let loaded_list = match anilist_user.as_deref() {
        Some(username) => state.anime_list.list(username).await.map(Some),
        None => Ok(None),
    };
    let anilist_unavailable = loaded_list.is_err();
    let AnimeList { watching, planned, mut favorites, known_ids } =
        loaded_list.ok().flatten().unwrap_or_default();
    rotate_daily(&mut favorites);

    let mut seeds = choose_seeds(&history, &favorites, &state.db.list_watchlist()?);
    seeds.extend(genre_seeds(&history));
    let mut suggested = state.recommendations.shelves(&seeds).await;
    for shelf in &mut suggested {
        shelf.items.retain(|item| !known_ids.contains(&item.id));
    }

    let from_list = |title: &str, items| Shelf {
        title: title.to_string(),
        source: "Sua lista no AniList".to_string(),
        items,
    };
    let own = [
        from_list("Você está assistindo", watching),
        from_list("Na sua lista para assistir", planned),
    ];

    let mut listed: Vec<Shelf> = own.into_iter().chain(suggested).collect();
    let watched_ids: HashSet<String> = history.iter().map(|entry| entry.media_id.clone()).collect();
    drop_repeats(&mut listed, &watched_ids);

    let addons = state.enabled_addons()?;
    let mut shelves = Vec::new();
    for shelf in listed {
        shelves.push(openable(&state, &addons, shelf).await);
    }
    shelves.retain(|shelf| !shelf.items.is_empty());

    let has_history = !history.is_empty();
    if has_history {
        shelves.insert(0, history_shelf(history, &addons));
    }
    Ok(Json(RecommendationsResponse { has_history, anilist_user, anilist_unavailable, shelves }))
}

/// Each title stays only on the first shelf it appears on, and watched titles on none;
/// shelves left empty are removed.
fn drop_repeats(shelves: &mut Vec<Shelf>, watched_ids: &HashSet<String>) {
    let mut shown: HashSet<String> = watched_ids.clone();
    for shelf in shelves.iter_mut() {
        shelf.items.retain(|item| shown.insert(item.id.clone()));
    }
    shelves.retain(|shelf| !shelf.items.is_empty());
}

/// Starts from a different favorite each day, so the suggestions do not go stale.
fn rotate_daily(favorites: &mut [FavoriteAnime]) {
    if favorites.is_empty() {
        return;
    }
    let seconds = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let day = (seconds / SECONDS_PER_DAY) as usize;
    favorites.rotate_left(day * SEEDS_PER_ORIGIN % favorites.len());
}

#[derive(Deserialize)]
pub(crate) struct ConnectAniListRequest {
    username: String,
}

/// Only the public profile is read, so the username is all that is needed.
pub(crate) async fn connect_anilist(
    State(state): State<AppState>,
    Json(req): Json<ConnectAniListRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let username = req.username.trim();
    if username.is_empty() {
        return Err(ApiError(CoreError::InvalidUrl("AniList username is required".into())));
    }
    state.anime_list.list(username).await.map_err(|err| match err {
        CoreError::Http(ref http) if http.status().is_some_and(|s| s.is_client_error() && s != 429) => {
            CoreError::NotFound(format!("public AniList profile {username}"))
        }
        other => other,
    })?;
    state.db.set_setting(ANILIST_USER_SETTING, Some(username))?;
    Ok(Json(serde_json::json!({ "anilist_user": username })))
}

pub(crate) async fn disconnect_anilist(
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, ApiError> {
    state.db.set_setting(ANILIST_USER_SETTING, None)?;
    Ok(Json(serde_json::json!({ "anilist_user": null })))
}

pub(crate) async fn record_history(
    State(state): State<AppState>,
    Json(entry): Json<HistoryEntry>,
) -> Result<Json<serde_json::Value>, ApiError> {
    if entry.media_id.trim().is_empty() || entry.name.trim().is_empty() {
        return Err(ApiError(CoreError::InvalidUrl("media_id and name are required".into())));
    }
    state.db.record_history(&entry)?;
    Ok(Json(serde_json::json!({ "recorded": true })))
}

pub(crate) async fn list_progress(
    State(state): State<AppState>,
) -> Result<Json<Vec<WatchProgress>>, ApiError> {
    Ok(Json(state.db.list_progress()?))
}

#[derive(Deserialize)]
pub(crate) struct SaveProgressRequest {
    media_id: String,
    position: f64,
    duration: f64,
}

pub(crate) async fn save_progress(
    State(state): State<AppState>,
    Json(req): Json<SaveProgressRequest>,
) -> Result<Json<WatchProgress>, ApiError> {
    let progress = WatchProgress::new(&req.media_id, req.position, req.duration)
        .ok_or_else(|| ApiError(CoreError::InvalidUrl("invalid progress".into())))?;
    state.db.save_progress(&progress)?;
    Ok(Json(progress))
}

pub(crate) async fn clear_history(
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, ApiError> {
    state.db.clear_history()?;
    Ok(Json(serde_json::json!({ "cleared": true })))
}

/// Recent plays and favorites share the first slots; what is left goes to older plays and
/// then to monitored titles.
fn choose_seeds(
    history: &[HistoryEntry],
    favorites: &[FavoriteAnime],
    watchlist: &[WatchlistEntry],
) -> Vec<Seed> {
    let from_history = |entry: &HistoryEntry| Seed {
        heading: format!("Porque você assistiu {}", entry.name),
        name: entry.name.clone(),
        media_type: entry.media_type.clone(),
        genres: entry.genres.clone(),
        is_anime: entry.is_anime || is_anime_id(&entry.media_id),
        anilist_id: None,
    };
    let recent = history.iter().take(SEEDS_PER_ORIGIN).map(from_history);
    let older = history.iter().skip(SEEDS_PER_ORIGIN).map(from_history);
    let liked = favorites.iter().take(SEEDS_PER_ORIGIN).map(|favorite| Seed {
        heading: format!("Porque você gostou de {}", favorite.name),
        name: favorite.name.clone(),
        media_type: "series".into(),
        genres: Vec::new(),
        is_anime: true,
        anilist_id: Some(favorite.anilist_id),
    });
    let monitored = watchlist
        .iter()
        .filter(|entry| entry.media_type == "anime" || is_anime_id(&entry.media_id))
        .map(|entry| Seed {
            heading: format!("Porque {} está na sua lista", entry.title),
            name: entry.title.clone(),
            media_type: entry.media_type.clone(),
            genres: Vec::new(),
            is_anime: true,
            anilist_id: None,
        });

    let mut seeds: Vec<Seed> = Vec::new();
    for seed in recent.chain(liked).chain(older).chain(monitored) {
        if seeds.len() < MAX_SEEDS && seeds.iter().all(|known| known.name != seed.name) {
            seeds.push(seed);
        }
    }
    seeds
}

/// One shelf per (type, genre) pair the user watches most; ties go to the most recent play.
fn genre_seeds(history: &[HistoryEntry]) -> Vec<Seed> {
    let mut counts: Vec<((&str, &str), usize)> = Vec::new();
    let movies_and_series = history.iter().filter(|entry| {
        !entry.is_anime
            && !is_anime_id(&entry.media_id)
            && matches!(entry.media_type.as_str(), "movie" | "series")
    });
    for entry in movies_and_series {
        for genre in &entry.genres {
            let pair = (entry.media_type.as_str(), genre.as_str());
            match counts.iter_mut().find(|(known, _)| *known == pair) {
                Some((_, count)) => *count += 1,
                None => counts.push((pair, 1)),
            }
        }
    }
    // Stable sort: equal counts keep first-seen order, i.e. the most recent play first.
    counts.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    counts
        .into_iter()
        .take(MAX_GENRE_SHELVES)
        .map(|((media_type, genre), _)| {
            let kind = if media_type == "movie" { "filmes" } else { "séries" };
            Seed {
                heading: format!("Mais {kind} de {}", genre_label(genre)),
                name: format!("genre:{media_type}:{genre}"),
                media_type: media_type.to_string(),
                genres: vec![genre.to_string()],
                is_anime: false,
                anilist_id: None,
            }
        })
        .collect()
}

/// Cinemeta's genres in Portuguese; any other genre is shown as the addon wrote it.
fn genre_label(genre: &str) -> String {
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
        "Sport" => "esporte",
        "Thriller" => "suspense",
        "War" => "guerra",
        "Western" => "faroeste",
        other => other,
    };
    label.to_string()
}

fn is_anime_id(id: &str) -> bool {
    ANIME_ID_PREFIXES.iter().any(|prefix| id.starts_with(prefix))
}

fn history_shelf(history: Vec<HistoryEntry>, addons: &[InstalledAddon]) -> OpenableShelf {
    let items = history
        .into_iter()
        .filter_map(|entry| {
            let addon_id = entry.addon_id?;
            addons.iter().any(|a| a.id == addon_id).then_some(OpenableItem {
                addon_id,
                last_episode: entry.last_episode,
                item: CatalogItem {
                    id: entry.media_id,
                    media_type: entry.media_type,
                    name: entry.name,
                    poster: entry.poster,
                    background: entry.background,
                    description: None,
                    genres: serde_json::Value::Null,
                    release_info: None,
                },
            })
        })
        .collect();
    OpenableShelf { title: "Assistidos recentemente".into(), source: String::new(), items }
}

/// Titles no installed addon can open are left out instead of leading to an empty page.
async fn openable(state: &AppState, addons: &[InstalledAddon], shelf: Shelf) -> OpenableShelf {
    let mut items = Vec::new();
    for item in shelf.items {
        for addon in addons {
            if state.addon_supports(addon, "meta", &item.media_type, &item.id).await {
                items.push(OpenableItem {
                    addon_id: addon.id.clone(),
                    last_episode: None,
                    item,
                });
                break;
            }
        }
    }
    OpenableShelf { title: shelf.title, source: shelf.source, items }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn played_titles_come_before_monitored_ones() {
        let history = [HistoryEntry {
            media_id: "tt1".into(),
            media_type: "series".into(),
            name: "Played".into(),
            addon_id: None,
            poster: None,
            background: None,
            genres: vec!["Drama".into()],
            is_anime: false,
            last_episode: None,
        }];
        let watch = |media_id: &str, title: &str| WatchlistEntry {
            id: title.into(),
            media_id: media_id.into(),
            media_type: "series".into(),
            title: title.into(),
            enabled: true,
            ..WatchlistEntry::default()
        };
        let favorites = [FavoriteAnime { anilist_id: 7, name: "Favorite".into() }];
        let watchlist = [watch("kitsu:1", "Anime"), watch("tt2", "No genre")];
        let seeds = choose_seeds(&history, &favorites, &watchlist);
        let names: Vec<_> = seeds.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Played", "Favorite", "Anime"]);
        assert!(!seeds[0].is_anime && seeds[2].is_anime);
        assert_eq!(seeds[1].anilist_id, Some(7));
    }

    fn played(name: &str, media_type: &str, genres: &[&str], is_anime: bool) -> HistoryEntry {
        HistoryEntry {
            media_id: name.into(),
            media_type: media_type.into(),
            name: name.into(),
            addon_id: None,
            poster: None,
            background: None,
            genres: genres.iter().map(|g| g.to_string()).collect(),
            is_anime,
            last_episode: None,
        }
    }

    #[test]
    fn genre_shelves_follow_most_watched_genres() {
        let history = [
            played("a", "series", &["Drama", "Crime"], false),
            played("b", "series", &["Drama"], false),
            played("c", "movie", &["Sci-Fi"], false),
            played("d", "series", &["Action"], true),
            played("e", "series", &["Action"], true),
        ];
        let seeds = genre_seeds(&history);
        let headings: Vec<_> = seeds.iter().map(|s| s.heading.as_str()).collect();
        assert_eq!(
            headings,
            ["Mais séries de drama", "Mais séries de crime", "Mais filmes de ficção científica"]
        );
        assert_eq!(seeds[2].media_type, "movie");
        assert!(seeds.iter().all(|s| s.genres.len() == 1 && !s.is_anime));
        assert!(genre_seeds(&[played("x", "series", &[], false)]).is_empty());
    }

    #[test]
    fn each_title_shows_once_and_watched_ones_never() {
        let shelf = |title: &str, ids: &[&str]| Shelf {
            title: title.into(),
            source: String::new(),
            items: ids
                .iter()
                .map(|id| {
                    serde_json::from_value(serde_json::json!({ "id": id, "type": "movie", "name": id }))
                        .unwrap()
                })
                .collect(),
        };
        let mut shelves = vec![shelf("A", &["x", "y"]), shelf("B", &["y", "z"]), shelf("C", &["w"])];
        drop_repeats(&mut shelves, &HashSet::from(["w".to_string()]));
        let left: Vec<(&str, Vec<&str>)> = shelves
            .iter()
            .map(|s| (s.title.as_str(), s.items.iter().map(|i| i.id.as_str()).collect()))
            .collect();
        assert_eq!(left, [("A", vec!["x", "y"]), ("B", vec!["z"])]);
    }

    #[test]
    fn untranslated_genre_keeps_its_name() {
        assert_eq!(genre_label("Game-Show"), "Game-Show");
        assert_eq!(genre_label("Sci-Fi"), "ficção científica");
    }
}
