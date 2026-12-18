use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::{get, post},
    Json, Router,
};
use std::sync::{Arc, Mutex};
use stream4fun_core::db::Database;
use stream4fun_core::recommend::{
    AniListSource, AnimeListAccount, ImdbSource, RecommendationService,
};
use stream4fun_server::{build_router, Access, AppState, UpdateChecker};
use tokio::net::TcpListener;

#[derive(Clone, Default)]
struct MockTvState {
    actions: Arc<Mutex<Vec<(String, String)>>>,
}

async fn spawn_mock_addon() -> String {
    let video_bytes: &'static [u8] = b"FAKE_MP4_HEADER_STREAM4FUN_E2E_PAYLOAD_1234567890";

    let app = Router::new()
        .route(
            "/manifest.json",
            get(|| async {
                Json(serde_json::json!({
                    "id": "org.mock.addon",
                    "name": "Mock Stremio Addon",
                    "version": "1.0.0",
                    "types": ["movie", "series"],
                    "catalogs": [
                        { "type": "movie", "id": "top", "name": "Top Movies", "extra": [{ "name": "search" }] },
                        { "type": "movie", "id": "unsearchable", "name": "Ignores search" }
                    ],
                    "resources": ["catalog", "meta", "stream", "subtitles"],
                    "addonCatalogs": [{ "type": "all", "id": "community" }]
                }))
            }),
        )
        .route(
            "/unconfigured/manifest.json",
            get(|| async {
                Json(serde_json::json!({
                    "id": "org.unconfigured", "name": "Needs setup", "version": "1.0.0",
                    "resources": [], "types": [], "catalogs": [],
                    "behaviorHints": { "configurationRequired": true }
                }))
            }),
        )
        .route(
            "/addon_catalog/all/community.json",
            get(|| async {
                let entry = |id: &str, url: &str| {
                    serde_json::json!({
                        "transportUrl": url,
                        "manifest": { "id": id, "name": id, "version": "1", "resources": ["stream"] }
                    })
                };
                Json(serde_json::json!({
                    "addons": [
                        entry("org.mock.addon", "https://a.example.com/manifest.json"),
                        entry("org.new", "https://b.example.com/manifest.json"),
                        entry("org.legacy", "ipfs://c/manifest.json"),
                        { "broken": true }
                    ]
                }))
            }),
        )
        .route(
            "/catalog/movie/top.json",
            get(|| async {
                Json(serde_json::json!({
                    "metas": [{
                        "id": "tt999",
                        "type": "movie",
                        "name": "Big Buck Bunny"
                    }]
                }))
            }),
        )
        .route(
            "/catalog/movie/top/search=Bunny.json",
            get(|| async {
                Json(serde_json::json!({
                    "metas": [{
                        "id": "tt999",
                        "type": "movie",
                        "name": "Big Buck Bunny"
                    }]
                }))
            }),
        )
        .route(
            "/catalog/movie/unsearchable/search=Bunny.json",
            get(|| async {
                Json(serde_json::json!({
                    "metas": [{ "id": "tt000", "type": "movie", "name": "Unrelated" }]
                }))
            }),
        )
        .route(
            "/meta/movie/tt999.json",
            get(|| async {
                Json(serde_json::json!({
                    "meta": {
                        "id": "tt999",
                        "type": "movie",
                        "name": "Big Buck Bunny",
                        "videos": []
                    }
                }))
            }),
        )
        .route(
            "/releases/latest",
            get(|| async {
                Json(serde_json::json!({
                    "tag_name": "v999.0.0",
                    "html_url": "https://github.com/a/b/releases/tag/v999.0.0"
                }))
            }),
        )
        .route(
            "/anilist",
            post(|Json(body): Json<serde_json::Value>| async move {
                if body["variables"]["user"] != "fulano" {
                    return (StatusCode::NOT_FOUND, Json(serde_json::json!({ "data": null })));
                }
                let response = serde_json::json!({ "data": { "MediaListCollection": { "lists": [{
                    "entries": [{
                        "status": "CURRENT", "score": 0, "updatedAt": 1,
                        "media": {
                            "id": 1, "idMal": 10, "isAdult": false, "format": "TV",
                            "bannerImage": null, "coverImage": null,
                            "title": { "romaji": "Anime", "english": null }
                        }
                    }]
                }] } } });
                (StatusCode::OK, Json(response))
            }),
        )
        .route(
            "/catalog/series/top.json",
            get(|| async {
                Json(serde_json::json!({
                    "metas": [{ "id": "tt777", "type": "series", "name": "Mock Series" }]
                }))
            }),
        )
        .route(
            "/catalog/series/top/genre=Drama.json",
            get(|| async {
                Json(serde_json::json!({
                    "metas": [
                        { "id": "tt777", "type": "series", "name": "Mock Series", "genres": ["Drama"] },
                        { "id": "tt778", "type": "series", "name": "Similar", "genres": ["Drama"] }
                    ]
                }))
            }),
        )
        .route(
            "/meta/series/tt777.json",
            get(|| async {
                Json(serde_json::json!({
                    "meta": {
                        "id": "tt777",
                        "type": "series",
                        "name": "Mock Series",
                        "videos": [{
                            "id": "tt777:1:1",
                            "name": "Piloto",
                            "season": 1,
                            "number": 1,
                            "overview": "Primeiro episódio",
                            "thumbnail": "https://example.com/1.jpg"
                        }]
                    }
                }))
            }),
        )
        .route(
            "/stream/movie/tt999.json",
            get({
                let listener_port = Arc::new(Mutex::new(String::new()));
                let _ = listener_port;
                move |headers: HeaderMap| async move {
                    let host = headers
                        .get("host")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("127.0.0.1");
                    Json(serde_json::json!({
                        "streams": [
                            {
                                "name": "720p",
                                "title": "720p Torrent",
                                "infoHash": "deadbeef1234"
                            },
                            {
                                "name": "1080p",
                                "title": "1080p Direct HTTP",
                                "url": format!("http://{host}/video/sample.mp4")
                            }
                        ]
                    }))
                }
            }),
        )
        .route(
            "/subtitles/movie/tt999.json",
            get(|headers: HeaderMap| async move {
                let host = headers
                    .get("host")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("127.0.0.1");
                Json(serde_json::json!({
                    "subtitles": [{
                        "id": "sub-pt",
                        "url": format!("http://{host}/sub.vtt"),
                        "lang": "por"
                    }]
                }))
            }),
        )
        .route(
            "/sub.srt",
            get(|| async {
                "1\r\n00:00:01,000 --> 00:00:03,500\r\nOlá Stream4Fun!\r\n"
            }),
        )
        .route(
            "/hls/index.m3u8",
            get(|| async { "#EXTM3U\n#EXTINF:5,\nseg1.ts\n#EXT-X-ENDLIST\n" }),
        )
        .route("/hls/seg1.ts", get(|| async { "SEGMENT" }))
        .route(
            "/video/sample.mp4",
            get(move || async move { video_bytes }),
        )
        .route(
            "/video/unauthorized.mp4",
            get(|| async { axum::http::StatusCode::UNAUTHORIZED }),
        );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    format!("http://{addr}")
}

async fn spawn_mock_dlna_tv() -> (String, MockTvState) {
    let state = MockTvState::default();
    let app = Router::new()
        .route(
            "/AVTransport/control",
            post(
                |State(tv): State<MockTvState>, headers: HeaderMap, body: String| async move {
                    let action = headers
                        .get("SOAPACTION")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_string();
                    tv.actions.lock().unwrap().push((action, body));
                    "<s:Envelope/>"
                },
            ),
        )
        .with_state(state.clone());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{addr}/AVTransport/control"), state)
}

async fn spawn_stream4fun_server() -> (String, tempfile::TempDir) {
    let tmp = tempfile::tempdir().unwrap();
    let db = Database::open(&tmp.path().join("test.db")).unwrap();
    let state = AppState::new(db, tmp.path().join("downloads")).unwrap();
    let app = build_router(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{addr}"), tmp)
}

#[tokio::test]
async fn e2e_addon_monitor_download_range_and_dlna_cast() {
    let addon_url = spawn_mock_addon().await;
    let (tv_control_url, tv_state) = spawn_mock_dlna_tv().await;
    let (api_url, _tmp) = spawn_stream4fun_server().await;
    let client = reqwest::Client::new();

    // 1. Health check & UI tabs check
    let health: serde_json::Value = client
        .get(format!("{api_url}/api/health"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(health["status"], "ok");

    let ui_html = client
        .get(format!("{api_url}/"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(ui_html.contains("tab-movies"));
    assert!(ui_html.contains("tab-addons"));
    assert!(ui_html.contains("playerScreen"));

    // 2. Install Stremio-protocol addon
    let installed: serde_json::Value = client
        .post(format!("{api_url}/api/addons"))
        .json(&serde_json::json!({ "url": format!("{addon_url}/manifest.json") }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(installed["id"], "org.mock.addon");

    // 2b. Addon details and enable/disable
    let details: serde_json::Value = client
        .get(format!("{api_url}/api/addons/details"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(details[0]["id"], "org.mock.addon");
    assert_eq!(details[0]["status"], "online");
    assert_eq!(details[0]["resources"][2], "stream");

    // An addon that still needs configuration must not be reported as working
    let unconfigured_base = details[0]["base_url"].as_str().unwrap().to_string() + "/unconfigured";
    client
        .post(format!("{api_url}/api/addons"))
        .json(&serde_json::json!({ "url": unconfigured_base }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let details: serde_json::Value = client
        .get(format!("{api_url}/api/addons/details"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let unconfigured = details
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == "org.unconfigured")
        .unwrap();
    assert_eq!(unconfigured["status"], "setup");
    assert_eq!(unconfigured["configure_url"], format!("{unconfigured_base}/configure"));
    client
        .delete(format!("{api_url}/api/addons/org.unconfigured"))
        .send()
        .await
        .unwrap();

    // Other websites cannot read the addons
    let cross_site = client
        .get(format!("{api_url}/api/addons"))
        .header("origin", "https://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(cross_site.status(), 403);
    assert!(cross_site.headers().get("access-control-allow-origin").is_none());

    // Export, remove and restore the addon from the backup file
    let backup_url = format!("{api_url}/api/addons/backup");
    let mut backup: serde_json::Value =
        client.get(&backup_url).send().await.unwrap().json().await.unwrap();
    assert_eq!(backup["addons"][0]["id"], "org.mock.addon");
    client
        .delete(format!("{api_url}/api/addons/org.mock.addon"))
        .send()
        .await
        .unwrap();
    backup["addons"].as_array_mut().unwrap().push(serde_json::json!({
        "id": "bad", "name": "Bad", "manifest_url": "ftp://x", "base_url": "ftp://x",
        "version": "1", "enabled": true
    }));
    let report: serde_json::Value = client
        .post(&backup_url)
        .json(&backup)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(report["installed"][0]["id"], "org.mock.addon");
    assert_eq!(report["failed"].as_array().unwrap().len(), 1);
    backup["app"] = "other".into();
    let rejected = client.post(&backup_url).json(&backup).send().await.unwrap();
    assert_eq!(rejected.status(), 400);

    let discovered: serde_json::Value = client
        .get(format!("{api_url}/api/addons/discover"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(discovered.as_array().unwrap().len(), 2);
    assert_eq!(discovered[0]["installed"], true);
    assert_eq!(discovered[1]["id"], "org.new");
    assert_eq!(discovered[1]["installed"], false);

    for (enabled, expected_streams) in [(false, 0), (true, 2)] {
        let resp = client
            .patch(format!("{api_url}/api/addons/org.mock.addon"))
            .json(&serde_json::json!({ "enabled": enabled }))
            .send()
            .await
            .unwrap();
        assert!(resp.status().is_success());
        let streams: serde_json::Value = client
            .get(format!("{api_url}/api/streams/movie/tt999"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(streams["streams"].as_array().unwrap().len(), expected_streams);
    }

    // 3. List catalogs & search across addons
    let catalogs: serde_json::Value = client
        .get(format!("{api_url}/api/catalogs"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(catalogs[0]["catalog_id"], "top");

    let search: serde_json::Value = client
        .get(format!("{api_url}/api/search?q=Bunny&type=movie"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(search["items"][0]["id"], "tt999");
    assert_eq!(search["items"].as_array().unwrap().len(), 1);

    // 3b. Browse catalog via addon
    let catalog: serde_json::Value = client
        .get(format!("{api_url}/api/addons/org.mock.addon/catalog/movie/top"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(catalog["metas"][0]["id"], "tt999");

    // 3b.1 Episode list is normalized for clients
    let series: serde_json::Value = client
        .get(format!("{api_url}/api/addons/org.mock.addon/meta/series/tt777"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let episode = &series["meta"]["videos"][0];
    assert_eq!(episode["title"], "Piloto");
    assert_eq!(episode["episode"], 1);
    assert_eq!(episode["overview"], "Primeiro episódio");
    assert_eq!(episode["thumbnail"], "https://example.com/1.jpg");

    // 3c. Aggregate streams across all enabled addons
    let streams_resp: serde_json::Value = client
        .get(format!("{api_url}/api/streams/movie/tt999"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let streams = streams_resp["streams"].as_array().unwrap();
    assert_eq!(streams.len(), 2);
    assert_eq!(streams[0]["addonName"], "Mock Stremio Addon");

    // An id from another database falls back to its IMDb equivalent
    let via_alternate: serde_json::Value = client
        .get(format!("{api_url}/api/streams/movie/kitsu:1?alt=tt999"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(via_alternate, streams_resp);

    // 3c.1 Live variant emits one NDJSON line per addon with streams
    let live = client
        .get(format!("{api_url}/api/streams/movie/tt999/live"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let batches: Vec<serde_json::Value> =
        live.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(batches.len(), 1);
    assert_eq!(batches[0]["streams"], streams_resp["streams"]);

    // 3d. Aggregate subtitles & proxy stream for built-in player
    let subs_resp: serde_json::Value = client
        .get(format!("{api_url}/api/subtitles/movie/tt999"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(subs_resp["subtitles"][0]["lang"], "por");

    let live_subs: serde_json::Value = client
        .get(format!("{api_url}/api/subtitles/movie/tt999/live"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(live_subs, subs_resp);

    let stream_url = streams[1]["url"].as_str().unwrap();

    // HLS playlists are rewritten so that segments also go through the proxy
    let playlist = client
        .get(format!("{api_url}/api/proxy-stream"))
        .query(&[("url", stream_url.replace("/video/sample.mp4", "/hls/index.m3u8"))])
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let segment_path = playlist.lines().find(|l| !l.starts_with('#')).unwrap();
    let segment = client
        .get(format!("{api_url}{segment_path}"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(segment, "SEGMENT");

    let proxy_resp = client
        .get(format!("{api_url}/api/proxy-stream"))
        .query(&[("url", stream_url)])
        .send()
        .await
        .unwrap();
    assert_eq!(proxy_resp.status(), reqwest::StatusCode::OK);
    let proxied_bytes = proxy_resp.bytes().await.unwrap();
    assert!(proxied_bytes.starts_with(b"FAKE_MP4_HEADER"));

    let upstream_unauth = client
        .get(format!("{api_url}/api/proxy-stream"))
        .query(&[("url", stream_url.replace("/video/sample.mp4", "/video/unauthorized.mp4"))])
        .send()
        .await
        .unwrap();
    assert_eq!(upstream_unauth.status(), reqwest::StatusCode::BAD_GATEWAY);

    let sub_vtt = client
        .get(format!("{api_url}/api/proxy-subtitle"))
        .query(&[("url", format!("{addon_url}/sub.srt"))])
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(sub_vtt.starts_with("WEBVTT"));
    assert!(sub_vtt.contains("00:00:01.000 --> 00:00:03.500"));

    // 3e. Save to the list without monitoring, then turn monitoring on and remove it
    let saved: serde_json::Value = client
        .post(format!("{api_url}/api/watchlist"))
        .json(&serde_json::json!({
            "media_id": "tt555", "media_type": "movie", "title": "Saved", "monitor": false,
            "poster": "https://example.com/p.jpg"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(saved["enabled"], false);
    let saved_url = format!("{api_url}/api/watchlist/{}", saved["id"].as_str().unwrap());
    let monitored = client
        .patch(&saved_url)
        .json(&serde_json::json!({ "monitor": true }))
        .send()
        .await
        .unwrap();
    assert!(monitored.status().is_success());
    let list: serde_json::Value = client
        .get(format!("{api_url}/api/watchlist"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list[0]["enabled"], true);
    assert_eq!(list[0]["poster"], "https://example.com/p.jpg");
    client.delete(&saved_url).send().await.unwrap();

    // 4. Add movie to watchlist with 1080p preference
    let watch: serde_json::Value = client
        .post(format!("{api_url}/api/watchlist"))
        .json(&serde_json::json!({
            "media_id": "tt999",
            "media_type": "movie",
            "title": "Big Buck Bunny",
            "preferred_quality": "1080p"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(watch["media_id"], "tt999");

    // 5. Run monitor -> picks 1080p HTTP stream & downloads file
    let report: serde_json::Value = client
        .post(format!("{api_url}/api/monitor/run"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(report["checked_items"], 1);
    let enqueued = report["enqueued_downloads"].as_array().unwrap();
    assert_eq!(enqueued.len(), 1);
    assert_eq!(enqueued[0]["status"], "completed");
    let download_id = enqueued[0]["id"].as_str().unwrap().to_string();

    // 6. Deduplication check: running monitor again enqueues nothing
    let report2: serde_json::Value = client
        .post(format!("{api_url}/api/monitor/run"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(report2["enqueued_downloads"].as_array().unwrap().len(), 0);

    // 7. Serve downloaded media with HTTP Range (206 Partial Content) for TVs
    let media_url = format!("{api_url}/media/{download_id}");
    let range_resp = client
        .get(&media_url)
        .header("Range", "bytes=0-14")
        .send()
        .await
        .unwrap();
    assert_eq!(range_resp.status(), reqwest::StatusCode::PARTIAL_CONTENT);
    let partial_bytes = range_resp.bytes().await.unwrap();
    assert_eq!(&partial_bytes[..], b"FAKE_MP4_HEADER");

    // 8. Cast media to mock DLNA Smart TV
    let cast_resp = client
        .post(format!("{api_url}/api/cast/play"))
        .json(&serde_json::json!({
            "protocol": "dlna",
            "control_url": tv_control_url,
            "media_url": media_url,
            "title": "Big Buck Bunny"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(cast_resp.status(), reqwest::StatusCode::OK);

    let tv_actions = tv_state.actions.lock().unwrap();
    assert_eq!(tv_actions.len(), 2);
    assert!(tv_actions[0].0.contains("SetAVTransportURI"));
    assert!(tv_actions[0].1.contains(&media_url));
    assert!(tv_actions[1].0.contains("Play"));
}

#[tokio::test]
async fn e2e_import_from_stremio_and_batch_urls() {
    let addon_url = spawn_mock_addon().await;
    let addon_manifest = format!("{addon_url}/manifest.json");

    // Mock Stremio Account API
    let stremio_app = Router::new()
        .route(
            "/api/login",
            post(|| async {
                Json(serde_json::json!({
                    "result": { "authKey": "mock-auth-key-123" }
                }))
            }),
        )
        .route(
            "/api/addonCollectionGet",
            post({
                let manifest = addon_manifest.clone();
                move |Json(body): Json<serde_json::Value>| async move {
                    assert_eq!(body["authKey"], "mock-auth-key-123");
                    Json(serde_json::json!({
                        "result": {
                            "addons": [
                                { "transportUrl": manifest },
                                { "transportUrl": "ftp://invalid-addon.example/manifest.json" }
                            ]
                        }
                    }))
                }
            }),
        );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let stremio_api = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        axum::serve(listener, stremio_app).await.unwrap();
    });

    let (api_url, _tmp) = spawn_stream4fun_server().await;
    let client = reqwest::Client::new();

    // 1. Import via Stremio account login
    let report: serde_json::Value = client
        .post(format!("{api_url}/api/addons/import-stremio"))
        .json(&serde_json::json!({
            "email": "user@example.com",
            "password": "secret",
            "api_base_url": stremio_api
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    assert_eq!(report["installed"].as_array().unwrap().len(), 1);
    assert_eq!(report["installed"][0]["id"], "org.mock.addon");
    assert_eq!(report["failed"].as_array().unwrap().len(), 1);

    // 2. Import via batch URLs
    let batch_report: serde_json::Value = client
        .post(format!("{api_url}/api/addons/import-urls"))
        .json(&serde_json::json!({
            "urls": [addon_manifest]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(batch_report["installed"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn e2e_seeds_default_catalog_once() {
    let addon_url = spawn_mock_addon().await;
    let manifest = format!("{addon_url}/manifest.json");
    let tmp = tempfile::tempdir().unwrap();
    let db = Database::open(&tmp.path().join("seed.db")).unwrap();
    let state = AppState::new(db.clone(), tmp.path().join("downloads")).unwrap();

    stream4fun_server::ensure_default_catalog(&state, &manifest).await;
    stream4fun_server::ensure_default_catalog(&state, &manifest).await;

    let addons = db.list_addons().unwrap();
    assert_eq!(addons.len(), 1);
    assert_eq!(addons[0].id, "org.mock.addon");
}

#[tokio::test]
async fn e2e_recommends_from_watch_history() {
    let addon_url = spawn_mock_addon().await;
    let tmp = tempfile::tempdir().unwrap();
    let db = Database::open(&tmp.path().join("rec.db")).unwrap();
    let mut state = AppState::new(db, tmp.path().join("downloads")).unwrap();
    state.recommendations = Arc::new(RecommendationService::new(vec![Arc::new(
        ImdbSource::new(state.addon_client.clone(), &addon_url),
    )]));
    state.updates = Arc::new(UpdateChecker::with_url(
        reqwest::Client::new(),
        Some(format!("{addon_url}/releases/latest")),
    ));
    state.anime_list = Arc::new(AnimeListAccount::new(AniListSource::with_url(
        reqwest::Client::new(),
        &format!("{addon_url}/anilist"),
    )));
    stream4fun_server::install_single_addon(&state, &addon_url).await.unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let api_url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });
    let client = reqwest::Client::new();
    let recommendations = || async {
        client
            .get(format!("{api_url}/api/recommendations"))
            .send()
            .await
            .unwrap()
            .json::<serde_json::Value>()
            .await
            .unwrap()
    };

    let update: serde_json::Value = client
        .get(format!("{api_url}/api/update"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(update["latest"], "999.0.0");
    assert_eq!(update["release_url"], "https://github.com/a/b/releases/tag/v999.0.0");

    let before = recommendations().await;
    assert_eq!(before["has_history"], false);
    assert_eq!(before["shelves"][0]["title"], "Séries populares");

    client
        .post(format!("{api_url}/api/history"))
        .json(&serde_json::json!({
            "media_id": "tt777", "media_type": "series", "name": "Mock Series",
            "addon_id": "org.mock.addon", "genres": ["Drama"], "last_episode": "T1:E1"
        }))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    let after = recommendations().await;
    assert_eq!(after["has_history"], true);
    assert_eq!(after["shelves"][0]["title"], "Continue assistindo");
    assert_eq!(after["shelves"][0]["items"][0]["id"], "tt777");
    assert_eq!(after["shelves"][0]["items"][0]["last_episode"], "T1:E1");

    let progress_url = format!("{api_url}/api/progress");
    let save = |body: serde_json::Value| client.post(&progress_url).json(&body).send();
    let saved = save(serde_json::json!({
        "media_id": "tt777:1:1", "position": 300.5, "duration": 1200
    }));
    assert!(saved.await.unwrap().status().is_success());
    let invalid = save(serde_json::json!({ "media_id": "x", "position": 1, "duration": 0 }));
    assert_eq!(invalid.await.unwrap().status(), 400);
    let progress: serde_json::Value =
        client.get(&progress_url).send().await.unwrap().json().await.unwrap();
    assert_eq!(progress[0]["position"], 300.5);
    assert_eq!(progress[0]["finished"], false);
    assert_eq!(after["shelves"][1]["title"], "Porque você assistiu Mock Series");
    assert_eq!(after["shelves"][1]["items"].as_array().unwrap().len(), 1);
    assert_eq!(after["shelves"][1]["items"][0]["id"], "tt778");
    assert_eq!(after["shelves"][1]["items"][0]["addon_id"], "org.mock.addon");

    client.delete(format!("{api_url}/api/history")).send().await.unwrap();
    assert_eq!(recommendations().await["has_history"], false);

    // Connecting an AniList profile
    let connect = |username: &'static str| {
        client
            .put(format!("{api_url}/api/recommendations/anilist"))
            .json(&serde_json::json!({ "username": username }))
            .send()
    };
    assert_eq!(connect("ninguem").await.unwrap().status(), 404);
    assert!(recommendations().await["anilist_user"].is_null());

    assert!(connect(" fulano ").await.unwrap().status().is_success());
    let connected = recommendations().await;
    assert_eq!(connected["anilist_user"], "fulano");
    assert_eq!(connected["shelves"][0]["title"], "Você está assistindo");
    assert_eq!(connected["shelves"][0]["items"][0]["id"], "mal:10");

    client
        .delete(format!("{api_url}/api/recommendations/anilist"))
        .send()
        .await
        .unwrap();
    assert!(recommendations().await["anilist_user"].is_null());
}

#[tokio::test]
async fn e2e_password_protects_everything_but_login_and_health() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Database::open(&tmp.path().join("auth.db")).unwrap();
    let mut state = AppState::new(db, tmp.path().join("downloads")).unwrap();
    state.access = Arc::new(Access::new(Some("senha-de-teste".into()), vec![]));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });

    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let status = |path: &'static str, cookie: String| {
        let request = client.get(format!("{url}{path}")).header("cookie", cookie);
        async move { request.send().await.unwrap().status().as_u16() }
    };
    let login = |password: &'static str| {
        client.post(format!("{url}/login")).form(&[("password", password)]).send()
    };

    assert_eq!(status("/", String::new()).await, 303);
    assert_eq!(status("/login", String::new()).await, 200);
    assert_eq!(status("/api/health", String::new()).await, 200);
    for path in ["/api/addons", "/api/addons/backup", "/api/proxy-stream?url=http://x", "/media/1"] {
        assert_eq!(status(path, String::new()).await, 401, "{path}");
        assert_eq!(status(path, "s4f_session=invalida".into()).await, 401, "{path}");
    }

    let wrong = login("errada").await.unwrap();
    assert_eq!(wrong.status(), 401);
    assert!(wrong.headers().get("set-cookie").is_none());

    let signed_in = login("senha-de-teste").await.unwrap();
    assert_eq!(signed_in.status(), 303);
    let set_cookie = signed_in.headers()["set-cookie"].to_str().unwrap();
    assert!(set_cookie.contains("HttpOnly"));
    let cookie = set_cookie.split(';').next().unwrap().to_string();
    assert_eq!(status("/api/addons", cookie.clone()).await, 200);

    client.post(format!("{url}/logout")).header("cookie", &cookie).send().await.unwrap();
    assert_eq!(status("/api/addons", cookie).await, 401);
}
