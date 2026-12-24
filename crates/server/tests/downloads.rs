use axum::{extract::Path, http::{header, StatusCode}, response::IntoResponse, routing::get, Router};
use serde_json::{json, Value};
use std::time::Duration;
use stream4fun_core::{db::Database, download::{DownloadStatus, DownloadTask}};
use stream4fun_server::{build_router, AppState};
use tokio::net::TcpListener;

async fn serve(app: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

async fn source(Path(name): Path<String>) -> impl IntoResponse {
    let playlist = "application/vnd.apple.mpegurl";
    let (kind, body) = match name.as_str() {
        "master" => (playlist, "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=1\nmissing\n#EXT-X-STREAM-INF:BANDWIDTH=9\nhd\n"),
        "hd" => (playlist, "#EXTM3U\n#EXTINF:4,\none.js\n#EXTINF:3,\ntwo.js\n#EXT-X-ENDLIST\n"),
        "encrypted" => (playlist, "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\n#EXTINF:4,\none.js\n#EXT-X-ENDLIST\n"),
        "one.js" => {
            // Longer than any reasonable answer to the request that starts the download.
            tokio::time::sleep(Duration::from_millis(400)).await;
            ("application/javascript", "FIRST")
        }
        "two.js" => ("application/javascript", "SECOND"),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    ([(header::CONTENT_TYPE, kind)], body).into_response()
}

async fn finished(api: &str, id: &str) -> Value {
    for _ in 0..200 {
        let list: Vec<Value> = reqwest::get(format!("{api}/api/downloads")).await.unwrap().json().await.unwrap();
        let task = list.into_iter().find(|task| task["id"] == id).unwrap();
        if task["status"] == "completed" || task["status"] == "failed" {
            return task;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("download {id} did not finish");
}

#[tokio::test]
async fn downloads_hls_in_background_as_a_playable_file() {
    let origin = serve(Router::new().route("/:name", get(source))).await;
    let tmp = tempfile::tempdir().unwrap();
    let db = Database::open(&tmp.path().join("d.db")).unwrap();
    let state = AppState::new(db, tmp.path().join("downloads")).unwrap();
    let api = serve(build_router(state)).await;
    let client = reqwest::Client::new();
    let start = |name: &str| {
        let body = json!({ "media_id": "tt1", "title": "Movie", "source": { "kind": "http", "url": format!("{origin}/{name}") } });
        let request = client.post(format!("{api}/api/downloads")).json(&body);
        async move { request.send().await.unwrap().json::<Value>().await.unwrap() }
    };

    let queued = start("master").await;
    assert_eq!(queued["status"], "queued");
    let id = queued["id"].as_str().unwrap();
    let done = finished(&api, id).await;
    assert_eq!(done["status"], "completed", "{done}");
    assert_eq!((&done["progress_bytes"], &done["total_bytes"]), (&json!(11), &json!(11)));

    let media = client.get(format!("{api}/media/{id}")).send().await.unwrap();
    assert_eq!(media.headers()["content-type"], "video/mp2t");
    assert_eq!(media.text().await.unwrap(), "FIRSTSECOND");
    let playlist = client.get(format!("{api}/media/{id}/index.m3u8")).send().await.unwrap();
    assert!(playlist.text().await.unwrap().contains(&format!("#EXT-X-BYTERANGE:6@5\n/media/{id}\n")));

    let refused = start("encrypted").await;
    let refused = finished(&api, refused["id"].as_str().unwrap()).await;
    assert_eq!(refused["status"], "failed");
    assert!(refused["error_message"].as_str().unwrap().contains("criptografado"));
}

#[tokio::test]
async fn downloads_cut_by_a_restart_are_reported_as_failed() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Database::open(&tmp.path().join("d.db")).unwrap();
    for (id, status) in [("cut", DownloadStatus::Downloading), ("done", DownloadStatus::Completed)] {
        db.insert_download(&DownloadTask {
            id: id.into(), media_id: id.into(), title: id.into(), source_url: String::new(), engine: "http".into(),
            status, progress_bytes: 0, total_bytes: None, local_path: None, error_message: None,
        })
        .unwrap();
    }
    AppState::new(db.clone(), tmp.path().join("downloads")).unwrap();
    assert_eq!(db.get_download("cut").unwrap().unwrap().status, DownloadStatus::Failed);
    assert_eq!(db.get_download("done").unwrap().unwrap().status, DownloadStatus::Completed);
}
