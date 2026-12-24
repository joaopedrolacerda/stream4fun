pub mod classify;
pub mod genre;
mod manifest_cache;
pub mod seasons;

pub use manifest_cache::{ManifestCache, ManifestStatus};

use crate::error::{CoreError, CoreResult};
use reqwest::Client;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Stremio-compatible addon manifest.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub types: Vec<String>,
    #[serde(default)]
    pub catalogs: Vec<CatalogDescriptor>,
    #[serde(default)]
    pub resources: Vec<serde_json::Value>,
    /// Kept as raw JSON: a malformed optional field must not reject the whole addon.
    #[serde(default)]
    pub id_prefixes: serde_json::Value,
    #[serde(default)]
    pub logo: serde_json::Value,
    #[serde(default)]
    pub behavior_hints: serde_json::Value,
    #[serde(default)]
    pub addon_catalogs: serde_json::Value,
}

impl Manifest {
    /// `(type, id)` of the catalogs of other addons this one publishes. The `all` type
    /// already includes the others, so it replaces them when present.
    pub fn addon_catalog_keys(&self) -> Vec<(&str, &str)> {
        let keys: Vec<(&str, &str)> = self
            .addon_catalogs
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| Some((c["type"].as_str()?, c["id"].as_str()?)))
            .collect();
        keys.iter()
            .copied()
            .filter(|(media_type, id)| *media_type == "all" || !keys.contains(&("all", *id)))
            .collect()
    }

    pub fn requires_configuration(&self) -> bool {
        self.behavior_hints["configurationRequired"] == true
    }

    pub fn is_adult(&self) -> bool {
        self.behavior_hints["adult"] == true
    }

    pub fn logo_url(&self) -> Option<&str> {
        self.logo.as_str().filter(|url| is_http_url(url))
    }

    /// Whether the addon serves a `/configure` page.
    pub fn is_configurable(&self) -> bool {
        self.behavior_hints["configurable"] == true || self.requires_configuration()
    }

    pub fn resource_names(&self) -> Vec<&str> {
        self.resources.iter().filter_map(resource_name).collect()
    }

    /// Whether the addon declares it can answer `resource` for this type and id.
    pub fn supports(&self, resource: &str, media_type: &str, id: &str) -> bool {
        self.resources
            .iter()
            .any(|declared| self.resource_matches(declared, resource, media_type, id))
    }

    /// Resources are either a plain name or an object overriding the manifest's
    /// `types`/`idPrefixes`.
    fn resource_matches(
        &self,
        declared: &serde_json::Value,
        resource: &str,
        media_type: &str,
        id: &str,
    ) -> bool {
        if resource_name(declared) != Some(resource) {
            return false;
        }
        let types = string_list(declared.get("types"))
            .unwrap_or_else(|| self.types.iter().map(String::as_str).collect());
        let prefixes = string_list(declared.get("idPrefixes"))
            .or_else(|| string_list(Some(&self.id_prefixes)))
            .unwrap_or_default();
        (types.is_empty() || types.contains(&media_type))
            && (prefixes.is_empty() || prefixes.iter().any(|p| id.starts_with(p)))
    }
}

fn resource_name(declared: &serde_json::Value) -> Option<&str> {
    declared.as_str().or_else(|| declared.get("name")?.as_str())
}

fn string_list(value: Option<&serde_json::Value>) -> Option<Vec<&str>> {
    Some(value?.as_array()?.iter().filter_map(|v| v.as_str()).collect())
}


/// An addon listed by another addon's `addon_catalog` resource.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishedAddon {
    pub transport_url: String,
    pub manifest: Manifest,
}

#[derive(Deserialize)]
struct AddonCatalogResponse {
    #[serde(default)]
    addons: Vec<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CatalogDescriptor {
    #[serde(rename = "type")]
    pub media_type: String,
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    /// Kept as raw JSON: a malformed optional field must not reject the whole addon.
    #[serde(default)]
    pub extra: serde_json::Value,
    /// Legacy notation for `extra`, still used by some addons.
    #[serde(default)]
    pub extra_supported: serde_json::Value,
    /// Legacy notation for the options of the `genre` extra.
    #[serde(default)]
    pub genres: serde_json::Value,
}

impl CatalogDescriptor {
    pub fn supports_search(&self) -> bool {
        self.supports_extra("search")
    }

    pub fn supports_skip(&self) -> bool {
        self.supports_extra("skip")
    }

    fn supports_extra(&self, name: &str) -> bool {
        let items = |list: &'_ serde_json::Value| list.as_array().cloned().unwrap_or_default();
        items(&self.extra).iter().any(|extra| extra["name"] == name)
            || items(&self.extra_supported).iter().any(|supported| supported == name)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstalledAddon {
    pub id: String,
    pub name: String,
    pub manifest_url: String,
    pub base_url: String,
    pub version: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogItem {
    pub id: String,
    #[serde(rename = "type")]
    pub media_type: String,
    pub name: String,
    #[serde(default)]
    pub poster: Option<String>,
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    pub genres: serde_json::Value,
    /// Release year as the addon writes it, e.g. "2026" or "2024–".
    #[serde(default, rename = "releaseInfo", skip_serializing_if = "Option::is_none")]
    pub release_info: Option<String>,
    /// Full release date, when the addon gives one, e.g. "2026-10-23T00:00:00.000Z".
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    pub released: serde_json::Value,
}

impl CatalogItem {
    pub fn genre_names(&self) -> Vec<&str> {
        string_list(Some(&self.genres)).unwrap_or_default()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogResponse {
    #[serde(default)]
    pub metas: Vec<CatalogItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", from = "RawVideoEpisode")]
pub struct VideoEpisode {
    pub id: String,
    pub title: Option<String>,
    pub season: Option<u32>,
    pub episode: Option<u32>,
    pub released: Option<String>,
    pub overview: Option<String>,
    pub thumbnail: Option<String>,
    /// The same episode in IMDb's numbering, when `id` uses another database (e.g. Kitsu).
    /// Many stream addons only know IMDb ids.
    pub alternate_id: Option<String>,
}

/// Addons disagree on episode field names (Cinemeta sends `name`/`number`, others
/// `title`/`episode`) and may send both, so serde aliases would fail as duplicates.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawVideoEpisode {
    id: String,
    title: Option<String>,
    name: Option<String>,
    season: Option<u32>,
    episode: Option<u32>,
    number: Option<u32>,
    released: Option<String>,
    first_aired: Option<String>,
    overview: Option<String>,
    description: Option<String>,
    thumbnail: Option<String>,
    #[serde(default, rename = "imdb_id")]
    imdb_id: serde_json::Value,
    #[serde(default)]
    imdb_season: serde_json::Value,
    #[serde(default)]
    imdb_episode: serde_json::Value,
}

impl RawVideoEpisode {
    fn imdb_episode_id(&self) -> Option<String> {
        let (imdb_id, season, episode) = (
            self.imdb_id.as_str()?,
            self.imdb_season.as_u64()?,
            self.imdb_episode.as_u64()?,
        );
        Some(format!("{imdb_id}:{season}:{episode}")).filter(|id| *id != self.id)
    }
}

fn first_non_blank(candidates: [Option<String>; 2]) -> Option<String> {
    candidates.into_iter().flatten().find(|s| !s.trim().is_empty())
}

/// Percent-encodes a value for use inside a URL path segment or query parameter.
pub fn encode_uri_component(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn is_http_url(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

impl From<RawVideoEpisode> for VideoEpisode {
    fn from(raw: RawVideoEpisode) -> Self {
        Self {
            alternate_id: raw.imdb_episode_id(),
            id: raw.id,
            title: first_non_blank([raw.title, raw.name]),
            season: raw.season,
            episode: raw.episode.or(raw.number),
            released: first_non_blank([raw.released, raw.first_aired]),
            overview: first_non_blank([raw.overview, raw.description]),
            thumbnail: raw.thumbnail.filter(|url| is_http_url(url)),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetaItem {
    pub id: String,
    #[serde(rename = "type")]
    pub media_type: String,
    pub name: String,
    #[serde(default)]
    pub poster: Option<String>,
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub videos: Vec<VideoEpisode>,
    #[serde(default)]
    pub imdb_id: serde_json::Value,
    #[serde(default)]
    pub genres: serde_json::Value,
    #[serde(default)]
    pub country: serde_json::Value,
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    pub released: serde_json::Value,
    /// Season to open first, when the list covers more than the title the user picked.
    #[serde(default, rename = "defaultSeason", skip_serializing_if = "Option::is_none")]
    pub default_season: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MetaResponse {
    pub meta: MetaItem,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamItem {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub info_hash: Option<String>,
    #[serde(default)]
    pub file_idx: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamResponse {
    #[serde(default)]
    pub streams: Vec<StreamItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubtitleItem {
    pub id: String,
    pub url: String,
    pub lang: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubtitlesResponse {
    #[serde(default)]
    pub subtitles: Vec<SubtitleItem>,
}

/// Addons on free hosting sleep when idle and can take close to a minute to wake up.
/// Used where waiting does not hold back other addons.
const WAKE_UP_TIMEOUT: Duration = Duration::from_secs(60);

/// Centralized, DRY HTTP/JSON client for Stremio-protocol addons.
#[derive(Clone)]
pub struct AddonClient {
    http: Client,
}

impl AddonClient {
    pub fn new(timeout_secs: u64) -> CoreResult<Self> {
        let http = Client::builder()
            .timeout(Duration::from_secs(timeout_secs))
            .user_agent(concat!("Stream4Fun/", env!("CARGO_PKG_VERSION")))
            .build()?;
        Ok(Self { http })
    }

    /// Normalizes a manifest URL and derives the addon base URL.
    pub fn normalize_manifest_url(raw_url: &str) -> CoreResult<(String, String)> {
        let trimmed = raw_url.trim();
        if !is_http_url(trimmed) {
            return Err(CoreError::InvalidUrl(
                "addon URL must start with http:// or https://".into(),
            ));
        }
        let manifest_url = if trimmed.ends_with("/manifest.json") {
            trimmed.to_string()
        } else {
            format!("{}/manifest.json", trimmed.trim_end_matches('/'))
        };
        let base_url = manifest_url
            .strip_suffix("/manifest.json")
            .unwrap_or(&manifest_url)
            .to_string();
        Ok((manifest_url, base_url))
    }

    /// Single shared JSON fetch helper used across all addon endpoints (DRY).
    async fn fetch_json<T: DeserializeOwned>(&self, url: &str) -> CoreResult<T> {
        Self::send_json(self.http.get(url)).await
    }

    async fn fetch_json_from_sleeping<T: DeserializeOwned>(&self, url: &str) -> CoreResult<T> {
        Self::send_json(self.http.get(url).timeout(WAKE_UP_TIMEOUT)).await
    }

    async fn send_json<T: DeserializeOwned>(request: reqwest::RequestBuilder) -> CoreResult<T> {
        let resp = request.send().await?.error_for_status()?;
        Ok(resp.json::<T>().await?)
    }

    /// Like `fetch_manifest`, but gives a sleeping addon time to wake up.
    pub async fn fetch_manifest_patiently(&self, manifest_url: &str) -> CoreResult<Manifest> {
        self.fetch_json_from_sleeping(manifest_url).await
    }

    pub async fn fetch_manifest(&self, manifest_url: &str) -> CoreResult<Manifest> {
        self.fetch_json(manifest_url).await
    }

    pub async fn fetch_catalog(
        &self,
        base_url: &str,
        media_type: &str,
        catalog_id: &str,
        search: Option<&str>,
    ) -> CoreResult<CatalogResponse> {
        let base = base_url.trim_end_matches('/');
        let url = match search {
            Some(q) if !q.trim().is_empty() => {
                let encoded = encode_uri_component(q.trim());
                format!("{base}/catalog/{media_type}/{catalog_id}/search={encoded}.json")
            }
            _ => format!("{base}/catalog/{media_type}/{catalog_id}.json"),
        };
        self.fetch_json(&url).await
    }

    /// Entries that are malformed or not installable over HTTP are skipped.
    pub async fn fetch_addon_catalog(
        &self,
        base_url: &str,
        media_type: &str,
        catalog_id: &str,
    ) -> CoreResult<Vec<PublishedAddon>> {
        let base = base_url.trim_end_matches('/');
        let url = format!("{base}/addon_catalog/{media_type}/{catalog_id}.json");
        let resp: AddonCatalogResponse = self.fetch_json(&url).await?;
        Ok(resp
            .addons
            .into_iter()
            .filter_map(|entry| serde_json::from_value::<PublishedAddon>(entry).ok())
            .filter(|a| is_http_url(&a.transport_url) && a.transport_url.ends_with("/manifest.json"))
            .collect())
    }

    pub async fn fetch_catalog_by_genre(
        &self,
        base_url: &str,
        media_type: &str,
        catalog_id: &str,
        genre: &str,
    ) -> CoreResult<CatalogResponse> {
        self.fetch_catalog_page(base_url, media_type, catalog_id, genre, 0).await
    }

    /// Titles of a genre after the first `skip` ones.
    pub async fn fetch_catalog_page(
        &self,
        base_url: &str,
        media_type: &str,
        catalog_id: &str,
        genre: &str,
        skip: usize,
    ) -> CoreResult<CatalogResponse> {
        let base = base_url.trim_end_matches('/');
        let genre = encode_uri_component(genre);
        let skip = if skip == 0 { String::new() } else { format!("&skip={skip}") };
        self.fetch_json(&format!("{base}/catalog/{media_type}/{catalog_id}/genre={genre}{skip}.json"))
            .await
    }

    pub async fn fetch_meta(
        &self,
        base_url: &str,
        media_type: &str,
        id: &str,
    ) -> CoreResult<MetaResponse> {
        let base = base_url.trim_end_matches('/');
        let url = format!("{base}/meta/{media_type}/{id}.json");
        self.fetch_json(&url).await
    }

    pub async fn fetch_streams(
        &self,
        base_url: &str,
        media_type: &str,
        id: &str,
    ) -> CoreResult<StreamResponse> {
        let base = base_url.trim_end_matches('/');
        let url = format!("{base}/stream/{media_type}/{id}.json");
        self.fetch_json_from_sleeping(&url).await
    }

    pub async fn fetch_subtitles(
        &self,
        base_url: &str,
        media_type: &str,
        id: &str,
    ) -> CoreResult<SubtitlesResponse> {
        let base = base_url.trim_end_matches('/');
        let url = format!("{base}/subtitles/{media_type}/{id}.json");
        self.fetch_json(&url).await
    }

    /// Single shared JSON POST helper (DRY).
    async fn post_json<B: Serialize, T: DeserializeOwned>(
        &self,
        url: &str,
        body: &B,
    ) -> CoreResult<T> {
        let resp = self.http.post(url).json(body).send().await?.error_for_status()?;
        let parsed = resp.json::<T>().await?;
        Ok(parsed)
    }

    /// Authenticates once against Stremio's API to obtain a transient `authKey`.
    pub async fn fetch_stremio_auth_key(
        &self,
        api_base_url: &str,
        email: &str,
        password: &str,
    ) -> CoreResult<String> {
        let base = api_base_url.trim_end_matches('/');
        let payload = serde_json::json!({
            "type": "Login",
            "email": email,
            "password": password,
            "facebook": false
        });
        let resp: serde_json::Value = self.post_json(&format!("{base}/api/login"), &payload).await?;
        if let Some(err_msg) = resp.get("error").and_then(|e| e.get("message")).and_then(|m| m.as_str()) {
            return Err(CoreError::InvalidUrl(format!("stremio login error: {err_msg}")));
        }
        resp.get("result")
            .and_then(|r| r.get("authKey"))
            .and_then(|k| k.as_str())
            .map(ToString::to_string)
            .ok_or_else(|| CoreError::InvalidUrl("stremio login did not return authKey".into()))
    }

    /// Fetches the user's addon `transportUrl` list from Stremio's `addonCollectionGet`.
    pub async fn fetch_stremio_collection(
        &self,
        api_base_url: &str,
        auth_key: &str,
    ) -> CoreResult<Vec<String>> {
        let base = api_base_url.trim_end_matches('/');
        let payload = serde_json::json!({
            "type": "AddonCollectionGet",
            "authKey": auth_key,
            "update": true
        });
        let resp: serde_json::Value = self
            .post_json(&format!("{base}/api/addonCollectionGet"), &payload)
            .await?;
        if let Some(err_msg) = resp.get("error").and_then(|e| e.get("message")).and_then(|m| m.as_str()) {
            return Err(CoreError::InvalidUrl(format!("stremio collection error: {err_msg}")));
        }
        let addons = resp
            .get("result")
            .and_then(|r| r.get("addons"))
            .and_then(|a| a.as_array())
            .ok_or_else(|| CoreError::InvalidUrl("stremio collection missing addons array".into()))?;

        let urls = addons
            .iter()
            .filter_map(|item| item.get("transportUrl").and_then(|u| u.as_str()))
            .map(ToString::to_string)
            .collect();
        Ok(urls)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_manifest_and_base_urls() {
        let (manifest, base) =
            AddonClient::normalize_manifest_url("https://example.com/addon/").unwrap();
        assert_eq!(manifest, "https://example.com/addon/manifest.json");
        assert_eq!(base, "https://example.com/addon");

        let (m2, b2) =
            AddonClient::normalize_manifest_url("http://127.0.0.1:7000/manifest.json").unwrap();
        assert_eq!(m2, "http://127.0.0.1:7000/manifest.json");
        assert_eq!(b2, "http://127.0.0.1:7000");
    }

    #[test]
    fn normalizes_episode_field_variants() {
        let cinemeta: VideoEpisode = serde_json::from_value(serde_json::json!({
            "id": "tt1:1:2", "name": "Pilot", "season": 1, "number": 2, "episode": 2,
            "firstAired": "2008-01-21T05:00:00.000Z", "released": "2008-01-21T05:00:00.000Z",
            "overview": "", "description": "Sinopse",
            "thumbnail": "https://example.com/1.jpg"
        }))
        .unwrap();
        assert_eq!(cinemeta.title.as_deref(), Some("Pilot"));
        assert_eq!(cinemeta.episode, Some(2));
        assert_eq!(cinemeta.overview.as_deref(), Some("Sinopse"));
        assert_eq!(cinemeta.thumbnail.as_deref(), Some("https://example.com/1.jpg"));

        let other: VideoEpisode = serde_json::from_value(serde_json::json!({
            "id": "x:3", "title": "Três", "name": "Three", "number": 3,
            "thumbnail": "javascript:alert(1)"
        }))
        .unwrap();
        assert_eq!(other.title.as_deref(), Some("Três"));
        assert_eq!(other.episode, Some(3));
        assert_eq!(other.season, None);
        assert_eq!(other.thumbnail, None);
        assert_eq!(other.alternate_id, None);

        let kitsu: VideoEpisode = serde_json::from_value(serde_json::json!({
            "id": "kitsu:12268:1", "season": 1, "episode": 1,
            "imdb_id": "tt5626028", "imdbSeason": 2, "imdbEpisode": 1
        }))
        .unwrap();
        assert_eq!(kitsu.alternate_id.as_deref(), Some("tt5626028:2:1"));
    }

    #[test]
    fn matches_declared_resources_types_and_prefixes() {
        let manifest: Manifest = serde_json::from_value(serde_json::json!({
            "id": "a", "name": "A", "version": "1",
            "types": ["movie"],
            "idPrefixes": ["tt"],
            "resources": [
                "meta",
                { "name": "stream", "types": ["movie", "anime"], "idPrefixes": ["tt", "kitsu"] }
            ]
        }))
        .unwrap();
        assert!(manifest.supports("meta", "movie", "tt1"));
        assert!(!manifest.supports("meta", "series", "tt1"));
        assert!(!manifest.supports("meta", "movie", "kitsu:1"));
        assert!(manifest.supports("stream", "anime", "kitsu:1"));
        assert!(!manifest.supports("subtitles", "movie", "tt1"));
    }

    #[test]
    fn prefers_the_all_type_among_addon_catalogs() {
        let manifest: Manifest = serde_json::from_value(serde_json::json!({
            "id": "a", "name": "A", "version": "1",
            "addonCatalogs": [
                { "type": "all", "id": "community" },
                { "type": "movie", "id": "community" },
                { "type": "movie", "id": "other" }
            ]
        }))
        .unwrap();
        assert_eq!(manifest.addon_catalog_keys(), [("all", "community"), ("movie", "other")]);
    }

    #[test]
    fn detects_searchable_catalogs_in_both_notations() {
        let parse = |extra: serde_json::Value| -> CatalogDescriptor {
            let mut base = serde_json::json!({ "type": "movie", "id": "top" });
            base.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            serde_json::from_value(base).unwrap()
        };
        assert!(parse(serde_json::json!({ "extra": [{ "name": "search" }] })).supports_search());
        assert!(parse(serde_json::json!({ "extraSupported": ["search"] })).supports_search());
        assert!(!parse(serde_json::json!({ "extra": [{ "name": "skip" }] })).supports_search());
        assert!(!parse(serde_json::json!({ "extra": null, "extraSupported": 1 })).supports_search());
    }

    #[test]
    fn rejects_non_http_urls() {
        assert!(AddonClient::normalize_manifest_url("ftp://example.com").is_err());
    }
}
