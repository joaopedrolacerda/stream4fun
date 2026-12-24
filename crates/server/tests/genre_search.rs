use axum::{extract::Path, http::StatusCode, routing::get, Json, Router};
use serde_json::{json, Value};
use stream4fun_core::{addon::genre, db::Database};
use stream4fun_server::{build_router, AppState};
use tokio::net::TcpListener;

async fn serve(app: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

fn movie(id: &str, released: &str, genres: &[&str]) -> Value {
    json!({ "id": id, "type": "movie", "name": id, "released": released, "genres": genres })
}

async fn catalog(Path((id, extra)): Path<(String, String)>) -> Result<Json<Value>, StatusCode> {
    let this_year = &genre::today()[..4];
    let metas = match (id.as_str(), extra.trim_end_matches(".json")) {
        ("top", "genre=Horror") => vec![
            movie("old", "1979-05-25T00:00:00Z", &["Horror"]),
            movie("future", "2999-01-01T00:00:00Z", &["Horror"]),
        ],
        ("top", "genre=Horror&skip=2") => vec![movie("page-two", "2001-01-01T00:00:00Z", &["Horror"])],
        ("top", "search=night") => vec![
            json!({ "id": "named-horror", "type": "movie", "name": "Night" }),
            json!({ "id": "named-comedy", "type": "movie", "name": "Night Out" }),
        ],
        ("year", extra) if extra == format!("genre={this_year}") => vec![
            movie("release", &format!("{this_year}-01-01T00:00:00Z"), &["Horror"]),
            movie("other-genre", &format!("{this_year}-01-01T00:00:00Z"), &["Comedy"]),
        ],
        _ => return Err(StatusCode::NOT_FOUND),
    };
    Ok(Json(json!({ "metas": metas })))
}

async fn meta(Path(id): Path<String>) -> Json<Value> {
    let id = id.trim_end_matches(".json");
    let genre = if id == "named-horror" { "Horror" } else { "Comedy" };
    Json(json!({ "meta": movie(id, "2010-01-01T00:00:00Z", &[genre]) }))
}

async fn manifest() -> Json<Value> {
    let this_year = genre::today()[..4].to_string();
    Json(json!({
        "id": "org.genres", "name": "Genres", "version": "1", "types": ["movie"],
        "resources": ["catalog", "meta"],
        "catalogs": [
            { "type": "movie", "id": "top", "extra": [
                { "name": "genre", "options": ["Horror", "Comedy", "Terror"] }, { "name": "search" }, { "name": "skip" }
            ] },
            { "type": "movie", "id": "year", "extra": [{ "name": "genre", "options": [this_year] }] }
        ]
    }))
}

#[tokio::test]
async fn searches_by_genre_newest_first() {
    let addon_url = serve(
        Router::new()
            .route("/manifest.json", get(manifest))
            .route("/catalog/movie/:id/:extra", get(catalog))
            .route("/meta/movie/:id", get(meta)),
    )
    .await;
    let tmp = tempfile::tempdir().unwrap();
    let db = Database::open(&tmp.path().join("genres.db")).unwrap();
    let state = AppState::new(db, tmp.path().join("downloads")).unwrap();
    stream4fun_server::install_single_addon(&state, &addon_url).await.unwrap();
    let api = serve(build_router(state)).await;

    let fetch = |path: &'static str| {
        let url = format!("{api}{path}");
        async move { reqwest::get(url).await.unwrap().json::<Value>().await.unwrap() }
    };
    let ids = |found: Value| -> Vec<String> {
        let items = found["items"].as_array().unwrap();
        items.iter().map(|item| item["id"].as_str().unwrap().to_string()).collect()
    };

    let genres = fetch("/api/genres").await;
    assert_eq!(genres, json!([
        { "id": "Horror", "label": "Terror" },
        { "id": "Comedy", "label": "Comédia" }
    ]));

    let by_genre = fetch("/api/search?genre=Horror").await;
    assert_eq!(by_genre["items"][0]["addon_id"], "org.genres");
    assert_eq!(ids(by_genre), ["release", "page-two", "old"]);
    assert_eq!(ids(fetch("/api/search?genre=Terror").await).len(), 3);
    assert!(ids(fetch("/api/search?genre=Horror&type=series").await).is_empty());

    // Name results carry no genre: it comes from each title's own page.
    assert_eq!(ids(fetch("/api/search?q=night&genre=Horror").await), ["named-horror"]);
    assert_eq!(ids(fetch("/api/search?q=night").await).len(), 2);
    assert!(ids(fetch("/api/search").await).is_empty());
}
