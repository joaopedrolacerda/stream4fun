//! Joins the seasons of a series that its catalog splits into separate titles.
//!
//! Anime databases such as Kitsu list each season as its own title, so opening the first one
//! would never show newer seasons. IMDb-based metadata has them all under a single title.

use super::{MetaItem, VideoEpisode};
use std::collections::HashMap;

/// Replaces the episodes of `meta` with the complete IMDb list, keeping the original ids as
/// alternates and any episode only the original catalog knows about.
pub fn merge_imdb_seasons(meta: &mut MetaItem, imdb_episodes: Vec<VideoEpisode>) {
    let Some(opened_season) = meta
        .videos
        .iter()
        .find_map(|v| imdb_numbering(v.alternate_id.as_deref()?))
        .map(|(season, _)| season)
    else {
        return;
    };
    if imdb_episodes.is_empty() {
        return;
    }

    // Episodes without a known IMDb number are dropped: theirs would clash with IMDb's.
    let mut own: HashMap<String, VideoEpisode> = std::mem::take(&mut meta.videos)
        .into_iter()
        .filter_map(|v| Some((v.alternate_id.clone()?, v)))
        .collect();

    let mut videos: Vec<VideoEpisode> = imdb_episodes
        .into_iter()
        .map(|imdb| match own.remove(&imdb.id) {
            Some(original) => combine(imdb, original),
            None => imdb,
        })
        .collect();
    videos.extend(own.into_values().map(with_imdb_numbering));
    videos.sort_by_key(|v| (v.season, v.episode));
    meta.videos = videos;
    meta.default_season = Some(opened_season);
}

/// Dates come from IMDb because anime databases use placeholders for unaired episodes.
fn combine(imdb: VideoEpisode, original: VideoEpisode) -> VideoEpisode {
    let title = [&original.title, &imdb.title]
        .into_iter()
        .flatten()
        .find(|title| !is_generic(title))
        .or(imdb.title.as_ref())
        .cloned();
    VideoEpisode {
        title,
        overview: imdb.overview.or(original.overview),
        thumbnail: original.thumbnail.or(imdb.thumbnail),
        released: imdb.released.or(original.released),
        alternate_id: Some(original.id),
        ..imdb
    }
}

fn with_imdb_numbering(mut video: VideoEpisode) -> VideoEpisode {
    if let Some((season, episode)) = video.alternate_id.as_deref().and_then(imdb_numbering) {
        video.season = Some(season);
        video.episode = Some(episode);
    }
    video
}

fn is_generic(title: &str) -> bool {
    title
        .strip_prefix("Episode ")
        .is_some_and(|rest| rest.chars().all(|c| c.is_ascii_digit()))
}

/// `tt123:2:5` → `(2, 5)`
fn imdb_numbering(id: &str) -> Option<(u32, u32)> {
    let mut parts = id.split(':').skip(1);
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(videos: serde_json::Value) -> MetaItem {
        serde_json::from_value(serde_json::json!({
            "id": "kitsu:1", "type": "series", "name": "A", "videos": videos
        }))
        .unwrap()
    }

    #[test]
    fn shows_newer_seasons_when_opening_the_first_one() {
        let mut opened = meta(serde_json::json!([
            { "id": "kitsu:1:1", "title": "Pilot", "season": 1, "episode": 1,
              "imdb_id": "tt1", "imdbSeason": 1, "imdbEpisode": 1 }
        ]));
        let imdb = meta(serde_json::json!([
            { "id": "tt1:1:1", "name": "Episode 1", "season": 1, "episode": 1 },
            { "id": "tt1:2:1", "name": "Return", "season": 2, "episode": 1 }
        ]));
        merge_imdb_seasons(&mut opened, imdb.videos);

        assert_eq!(opened.default_season, Some(1));
        assert_eq!(opened.videos.len(), 2);
        assert_eq!(opened.videos[0].id, "tt1:1:1");
        assert_eq!(opened.videos[0].alternate_id.as_deref(), Some("kitsu:1:1"));
        assert_eq!(opened.videos[0].title.as_deref(), Some("Pilot"));
        assert_eq!(opened.videos[1].id, "tt1:2:1");
    }

    #[test]
    fn keeps_episodes_imdb_does_not_list_yet() {
        let mut opened = meta(serde_json::json!([
            { "id": "kitsu:2:14", "season": 1, "episode": 14,
              "imdb_id": "tt1", "imdbSeason": 2, "imdbEpisode": 14 }
        ]));
        let imdb = meta(serde_json::json!([{ "id": "tt1:2:1", "season": 2, "episode": 1 }]));
        merge_imdb_seasons(&mut opened, imdb.videos);

        assert_eq!(opened.default_season, Some(2));
        let last = opened.videos.last().unwrap();
        assert_eq!((last.season, last.episode), (Some(2), Some(14)));
        assert_eq!(last.id, "kitsu:2:14");
    }

    #[test]
    fn leaves_titles_without_imdb_mapping_untouched() {
        let mut opened = meta(serde_json::json!([{ "id": "x:1", "season": 1, "episode": 1 }]));
        let imdb = meta(serde_json::json!([{ "id": "tt1:1:1", "season": 1, "episode": 1 }]));
        merge_imdb_seasons(&mut opened, imdb.videos);
        assert_eq!(opened.videos[0].id, "x:1");
        assert_eq!(opened.default_season, None);
    }
}
