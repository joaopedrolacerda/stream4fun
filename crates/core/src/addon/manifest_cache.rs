use super::{AddonClient, Manifest};
use crate::error::{CoreError, CoreResult};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

const FRESH_FOR: Duration = Duration::from_secs(10 * 60);
const RETRY_FAILED_AFTER: Duration = Duration::from_secs(60);
const FETCH_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub enum ManifestStatus {
    Available(Arc<Manifest>),
    /// The addon answered badly or late; its other endpoints may still work.
    Unavailable,
    /// The connection itself failed, so no endpoint of this addon can answer.
    Offline,
}

impl ManifestStatus {
    pub fn manifest(self) -> Option<Arc<Manifest>> {
        match self {
            Self::Available(manifest) => Some(manifest),
            Self::Unavailable | Self::Offline => None,
        }
    }

    fn fresh_for(&self) -> Duration {
        match self {
            Self::Available(_) => FRESH_FOR,
            Self::Unavailable | Self::Offline => RETRY_FAILED_AFTER,
        }
    }
}

struct Entry {
    status: ManifestStatus,
    checked_at: Instant,
}

impl Entry {
    fn new(status: ManifestStatus) -> Self {
        Self { status, checked_at: Instant::now() }
    }

    fn is_fresh(&self) -> bool {
        self.checked_at.elapsed() < self.status.fresh_for()
    }
}

type Slot = Arc<Mutex<Option<Entry>>>;

/// In-memory manifest cache. Failures are remembered too, and stale entries are served
/// while refreshing in background, so an offline addon only costs its timeout once.
#[derive(Clone)]
pub struct ManifestCache {
    client: AddonClient,
    slots: Arc<Mutex<HashMap<String, Slot>>>,
}

impl ManifestCache {
    pub fn new(client: AddonClient) -> Self {
        Self { client, slots: Arc::default() }
    }

    pub async fn get(&self, manifest_url: &str) -> Option<Arc<Manifest>> {
        self.status(manifest_url).await.manifest()
    }

    pub async fn status(&self, manifest_url: &str) -> ManifestStatus {
        let slot = self.slot(manifest_url).await;
        // Holding the slot during the first fetch makes concurrent callers share it.
        let mut guard = slot.lock().await;
        if let Some(entry) = guard.as_mut() {
            if !entry.is_fresh() {
                entry.checked_at = Instant::now();
                self.refresh_in_background(manifest_url, slot.clone());
            }
            return entry.status.clone();
        }
        let status = self.fetch_quickly(manifest_url).await;
        *guard = Some(Entry::new(status.clone()));
        if matches!(status, ManifestStatus::Unavailable) {
            // Probably slow or waking up: keep trying without making the caller wait.
            self.refresh_in_background(manifest_url, slot.clone());
        }
        status
    }

    pub async fn put(&self, manifest_url: &str, manifest: Manifest) {
        let slot = self.slot(manifest_url).await;
        *slot.lock().await = Some(Entry::new(ManifestStatus::Available(Arc::new(manifest))));
    }

    async fn slot(&self, manifest_url: &str) -> Slot {
        let mut slots = self.slots.lock().await;
        slots.entry(manifest_url.to_string()).or_default().clone()
    }

    async fn fetch_quickly(&self, manifest_url: &str) -> ManifestStatus {
        let request = self.client.fetch_manifest(manifest_url);
        match tokio::time::timeout(FETCH_TIMEOUT, request).await {
            Ok(result) => Self::status_of(result),
            Err(_) => {
                tracing::warn!("addon manifest timed out");
                ManifestStatus::Unavailable
            }
        }
    }

    fn status_of(result: CoreResult<Manifest>) -> ManifestStatus {
        match result {
            Ok(manifest) => ManifestStatus::Available(Arc::new(manifest)),
            Err(CoreError::Http(err)) if err.is_connect() => {
                tracing::warn!("addon offline");
                ManifestStatus::Offline
            }
            Err(err) => {
                tracing::warn!(error = %err, "addon manifest unavailable");
                ManifestStatus::Unavailable
            }
        }
    }

    fn refresh_in_background(&self, manifest_url: &str, slot: Slot) {
        let cache = self.clone();
        let url = manifest_url.to_string();
        tokio::spawn(async move {
            let status = Self::status_of(cache.client.fetch_manifest_patiently(&url).await);
            let mut guard = slot.lock().await;
            let had_manifest = matches!(
                guard.as_ref().map(|e| &e.status),
                Some(ManifestStatus::Available(_))
            );
            // A temporary failure must not hide an addon that was working.
            if matches!(status, ManifestStatus::Available(_)) || !had_manifest {
                *guard = Some(Entry::new(status));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn recovers_by_itself_after_a_failed_first_attempt() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/manifest.json", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let ok = r#"{"id":"a","name":"A","version":"1"}"#;
            for (status, body) in [("503 Service Unavailable", ""), ("200 OK", ok)] {
                let (mut socket, _) = listener.accept().unwrap();
                let _ = socket.read(&mut [0; 1024]);
                let length = body.len();
                write!(
                    socket,
                    "HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
                )
                .unwrap();
            }
        });

        let cache = ManifestCache::new(AddonClient::new(5).unwrap());
        assert!(cache.get(&url).await.is_none());
        for _ in 0..50 {
            if cache.get(&url).await.is_some() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("manifest was not refreshed in background");
    }

    #[tokio::test]
    async fn unreachable_addon_is_offline_until_a_manifest_is_stored() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/manifest.json", listener.local_addr().unwrap());
        drop(listener);

        let cache = ManifestCache::new(AddonClient::new(5).unwrap());
        assert!(matches!(cache.status(&url).await, ManifestStatus::Offline));

        let manifest = serde_json::from_value(serde_json::json!({
            "id": "a", "name": "A", "version": "1"
        }))
        .unwrap();
        cache.put(&url, manifest).await;
        assert_eq!(cache.get(&url).await.unwrap().id, "a");
    }
}
