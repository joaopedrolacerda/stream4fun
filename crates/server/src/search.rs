use crate::{collect_from_addons, ApiError, AppState};
use axum::{
    extract::{Query, State},
    Json,
};
use futures_util::{future::join_all, stream, StreamExt};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use stream4fun_core::addon::{genre, CatalogItem, InstalledAddon, Manifest};

const MAX_GENRE_RESULTS: usize = 100;
/// Title pages requested at once from an addon to find out genres.
const DETAIL_REQUESTS: usize = 10;

#[derive(Deserialize)]
pub(crate) struct SearchParams {
    #[serde(default)]
    q: String,
    #[serde(default, rename = "type")]
    media_type: String,
    #[serde(default)]
    genre: String,
}

/// A title together with the addon that listed it.
#[derive(Serialize)]
struct FoundTitle {
    addon_id: String,
    #[serde(flatten)]
    item: CatalogItem,
}

#[derive(Serialize)]
pub(crate) struct GenreOption {
    id: String,
    label: String,
}

/// By name, results keep the order of the addons; with a genre, the newest come first.
pub(crate) async fn search_all_addons(
    State(state): State<AppState>,
    Query(params): Query<SearchParams>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (name, genre) = (params.q.trim(), params.genre.trim());
    if name.is_empty() && genre.is_empty() {
        return Ok(Json(serde_json::json!({ "items": [] })));
    }

    let mut items = collect_from_addons(state.enabled_addons()?, |addon| {
        search_addon(&state, addon, &params)
    })
    .await;

    let mut seen = HashSet::new();
    items.retain(|found| seen.insert((found.item.media_type.clone(), found.item.id.clone())));
    if !genre.is_empty() {
        items = genre::newest_first(items, &genre::today(), |found| &found.item);
        items.truncate(MAX_GENRE_RESULTS);
    }
    Ok(Json(serde_json::json!({ "items": items })))
}

async fn search_addon(state: &AppState, addon: InstalledAddon, params: &SearchParams) -> Vec<FoundTitle> {
    let Some(manifest) = state.manifests.get(&addon.manifest_url).await else {
        return Vec::new();
    };
    let (name, genre) = (params.q.trim(), params.genre.trim());
    let items = if name.is_empty() {
        titles_of_genre(state, &addon, &manifest, &params.media_type, genre).await
    } else {
        let named = titles_by_name(state, &addon, &manifest, &params.media_type, name).await;
        if genre.is_empty() {
            named
        } else {
            let mut detailed = with_genres(state, &addon, &manifest, named).await;
            detailed.retain(|item| item.has_genre(genre));
            detailed
        }
    };
    items.into_iter().map(|item| FoundTitle { addon_id: addon.id.clone(), item }).collect()
}

/// Only catalogs declaring `search` are queried: the others ignore the term and
/// return their whole unrelated listing.
async fn titles_by_name(
    state: &AppState,
    addon: &InstalledAddon,
    manifest: &Manifest,
    media_type: &str,
    name: &str,
) -> Vec<CatalogItem> {
    let searches = manifest
        .catalogs
        .iter()
        .filter(|cat| cat.supports_search())
        .filter(|cat| media_type.is_empty() || cat.media_type == media_type)
        .map(|cat| {
            state
                .addon_client
                .fetch_catalog(&addon.base_url, &cat.media_type, &cat.id, Some(name))
        });
    join_all(searches).await.into_iter().flatten().flat_map(|resp| resp.metas).collect()
}

async fn titles_of_genre(
    state: &AppState,
    addon: &InstalledAddon,
    manifest: &Manifest,
    media_type: &str,
    genre: &str,
) -> Vec<CatalogItem> {
    let catalogs = manifest
        .catalogs
        .iter()
        .filter(|cat| cat.lists_videos())
        .filter(|cat| media_type.is_empty() || cat.media_type == media_type)
        .map(|cat| genre::fetch_genre(&state.addon_client, &addon.base_url, cat, genre));
    join_all(catalogs).await.into_iter().flatten().collect()
}

/// Search results often come without genres, which the title's own page has.
async fn with_genres(
    state: &AppState,
    addon: &InstalledAddon,
    manifest: &Manifest,
    items: Vec<CatalogItem>,
) -> Vec<CatalogItem> {
    let detailed = items.into_iter().map(|mut item| async move {
        let known = !item.genre_names().is_empty();
        if known || !manifest.supports("meta", &item.media_type, &item.id) {
            return item;
        }
        let page = state.addon_client.fetch_meta(&addon.base_url, &item.media_type, &item.id).await;
        if let Ok(page) = page {
            item.genres = page.meta.genres;
            item.released = page.meta.released;
        }
        item
    });
    stream::iter(detailed).buffered(DETAIL_REQUESTS).collect().await
}

pub(crate) async fn list_genres(
    State(state): State<AppState>,
) -> Result<Json<Vec<GenreOption>>, ApiError> {
    let names = collect_from_addons(state.enabled_addons()?, |addon| {
        let state = &state;
        async move {
            let manifest = state.manifests.get(&addon.manifest_url).await;
            manifest.map_or_else(Vec::new, |m| genre::genre_names(&m.catalogs))
        }
    })
    .await;
    let mut seen = HashSet::new();
    let genres = names
        .into_iter()
        .map(|id| GenreOption { label: capitalized(&genre::genre_label(&id)), id })
        .filter(|option| seen.insert(option.label.to_lowercase()))
        .collect();
    Ok(Json(genres))
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
}
