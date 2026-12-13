use super::{RecommendationSource, Seed, SHELF_SIZE};
use crate::addon::{AddonClient, CatalogItem};
use crate::error::CoreResult;
use async_trait::async_trait;

const POPULAR_CATALOG: &str = "top";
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
        let (series, movies) =
            tokio::try_join!(self.popular_of("series"), self.popular_of("movie"))?;
        Ok(vec![("Séries populares".into(), series), ("Filmes populares".into(), movies)])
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
}
