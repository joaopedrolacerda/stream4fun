use crate::db::Database;
use crate::error::{CoreError, CoreResult};
use futures_util::{stream, StreamExt};
use reqwest::{Client, Response, Url};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::AsyncWriteExt;

/// Segments fetched at once; each one is held in memory until written.
const PARALLEL_SEGMENTS: usize = 4;
const SEGMENT_ATTEMPTS: u32 = 3;
const SEGMENT_TIMEOUT: Duration = Duration::from_secs(60);
/// Playlists are small text files; the cap guards against a video mislabeled as one.
const MAX_PLAYLIST_BYTES: usize = 8 * 1024 * 1024;

/// Whether a response is an HLS playlist rather than media bytes.
pub fn is_playlist(url: &Url, content_type: Option<&str>) -> bool {
    content_type.is_some_and(|ct| ct.to_ascii_lowercase().contains("mpegurl"))
        || url.path().to_ascii_lowercase().ends_with(".m3u8")
}

/// Playlist stored next to a downloaded MPEG-TS file, which browsers only play through HLS.
pub fn local_playlist_path(media: &Path) -> PathBuf {
    let mut path = media.as_os_str().to_owned();
    path.push(".m3u8");
    PathBuf::from(path)
}

#[derive(Debug, PartialEq)]
struct Segment {
    url: Url,
    duration: f64,
    after_discontinuity: bool,
}

#[derive(Debug, PartialEq)]
struct MediaPlaylist {
    /// Header of fragmented MP4 streams; MPEG-TS has none.
    init: Option<Url>,
    segments: Vec<Segment>,
}

/// Joins every segment into a single file: `<stem>.mp4` or `<stem>.ts`, as the source is.
pub(super) async fn download(
    http: &Client,
    playlist: Response,
    stem: &Path,
    task_id: &str,
    db: &Database,
) -> CoreResult<PathBuf> {
    let media = media_playlist(http, playlist).await?;
    let path = stem.with_extension(if media.init.is_some() { "mp4" } else { "ts" });
    let result = write_segments(http, &media, &path, task_id, db).await;
    if result.is_err() {
        let _ = tokio::fs::remove_file(&path).await;
    }
    result.map(|()| path)
}

async fn media_playlist(http: &Client, response: Response) -> CoreResult<MediaPlaylist> {
    let (text, base) = read_playlist(response).await?;
    let Some(variant) = best_variant(&text, &base)? else {
        return parse_media(&text, &base);
    };
    let response = http.get(variant).timeout(SEGMENT_TIMEOUT).send().await?.error_for_status()?;
    let (text, base) = read_playlist(response).await?;
    parse_media(&text, &base)
}

async fn read_playlist(mut response: Response) -> CoreResult<(String, Url)> {
    let base = response.url().clone();
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        bytes.extend_from_slice(&chunk);
        if bytes.len() > MAX_PLAYLIST_BYTES {
            return Err(unsupported("a lista de trechos é grande demais"));
        }
    }
    Ok((String::from_utf8_lossy(&bytes).into_owned(), base))
}

async fn write_segments(
    http: &Client,
    media: &MediaPlaylist,
    path: &Path,
    task_id: &str,
    db: &Database,
) -> CoreResult<()> {
    let mut file = tokio::fs::File::create(path).await?;
    let mut written: u64 = 0;
    if let Some(init) = &media.init {
        let bytes = fetch_segment(http, init).await?;
        file.write_all(&bytes).await?;
        written += bytes.len() as u64;
    }

    let total = media.segments.len() as u64;
    let mut sizes = Vec::with_capacity(media.segments.len());
    let urls: Vec<Url> = media.segments.iter().map(|segment| segment.url.clone()).collect();
    let mut segments = stream::iter(urls)
        .map(|url| async move { fetch_segment(http, &url).await })
        .buffered(PARALLEL_SEGMENTS);
    while let Some(bytes) = segments.next().await {
        let bytes = bytes?;
        file.write_all(&bytes).await?;
        written += bytes.len() as u64;
        sizes.push(bytes.len() as u64);
        // The real size is only known at the end, so it is projected from what has arrived.
        let projected = written / sizes.len() as u64 * total;
        let expected = if sizes.len() as u64 == total { written } else { projected.max(written) };
        db.update_download_progress(task_id, written, Some(expected))?;
    }
    file.flush().await?;

    if media.init.is_none() {
        let playlist = local_playlist(&media.segments, &sizes, &format!("/media/{task_id}"));
        tokio::fs::write(local_playlist_path(path), playlist).await?;
    }
    Ok(())
}

async fn fetch_segment(http: &Client, url: &Url) -> CoreResult<Vec<u8>> {
    let mut attempt = 1;
    loop {
        match try_segment(http, url).await {
            Ok(bytes) => return Ok(bytes),
            Err(err) if attempt >= SEGMENT_ATTEMPTS => return Err(err.into()),
            Err(_) => tokio::time::sleep(Duration::from_millis(500) * attempt).await,
        }
        attempt += 1;
    }
}

async fn try_segment(http: &Client, url: &Url) -> reqwest::Result<Vec<u8>> {
    let response = http.get(url.clone()).timeout(SEGMENT_TIMEOUT).send().await?.error_for_status()?;
    Ok(response.bytes().await?.to_vec())
}

/// Address of the highest-bandwidth variant, or `None` when the text already lists segments.
fn best_variant(text: &str, base: &Url) -> CoreResult<Option<Url>> {
    let mut best: Option<(u64, &str, &str)> = None;
    let mut lines = text.lines().map(str::trim);
    while let Some(line) = lines.next() {
        let Some(attributes) = line.strip_prefix("#EXT-X-STREAM-INF:") else { continue };
        let Some(uri) = lines.by_ref().find(|l| !l.is_empty() && !l.starts_with('#')) else { break };
        let bandwidth = attribute(attributes, "BANDWIDTH").and_then(|b| b.parse().ok()).unwrap_or(0);
        if best.map_or(true, |(known, ..)| bandwidth > known) {
            best = Some((bandwidth, attributes, uri));
        }
    }
    let Some((_, attributes, uri)) = best else { return Ok(None) };

    if let Some(group) = attribute(attributes, "AUDIO") {
        let separate_audio = text
            .lines()
            .filter_map(|line| line.trim().strip_prefix("#EXT-X-MEDIA:"))
            .any(|media| {
                attribute(media, "TYPE") == Some("AUDIO")
                    && attribute(media, "GROUP-ID") == Some(group)
                    && attribute(media, "URI").is_some()
            });
        if separate_audio {
            return Err(unsupported("o áudio vem separado do vídeo"));
        }
    }
    resolve(uri, base).map(Some)
}

fn parse_media(text: &str, base: &Url) -> CoreResult<MediaPlaylist> {
    let mut init = None;
    let mut segments = Vec::new();
    let (mut duration, mut after_discontinuity, mut ended) = (0.0, false, false);
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if let Some(info) = line.strip_prefix("#EXTINF:") {
            duration = info.split(',').next().and_then(|d| d.trim().parse().ok()).unwrap_or(0.0);
        } else if let Some(key) = line.strip_prefix("#EXT-X-KEY:") {
            if attribute(key, "METHOD") != Some("NONE") {
                return Err(unsupported("o vídeo é criptografado"));
            }
        } else if let Some(map) = line.strip_prefix("#EXT-X-MAP:") {
            let uri = attribute(map, "URI").ok_or_else(|| unsupported("a lista de trechos está incompleta"))?;
            if init.is_some() || attribute(map, "BYTERANGE").is_some() {
                return Err(unsupported("o formato dos trechos não é aceito"));
            }
            init = Some(resolve(uri, base)?);
        } else if line.starts_with("#EXT-X-BYTERANGE") {
            return Err(unsupported("o formato dos trechos não é aceito"));
        } else if line == "#EXT-X-DISCONTINUITY" {
            after_discontinuity = true;
        } else if line == "#EXT-X-ENDLIST" {
            ended = true;
        } else if !line.starts_with('#') {
            segments.push(Segment { url: resolve(line, base)?, duration, after_discontinuity });
            after_discontinuity = false;
        }
    }
    if segments.is_empty() {
        return Err(unsupported("a lista de trechos está vazia"));
    }
    if !ended {
        return Err(unsupported("é uma transmissão ao vivo"));
    }
    Ok(MediaPlaylist { init, segments })
}

/// Describes the joined file as byte ranges of `uri`, one per original segment.
fn local_playlist(segments: &[Segment], sizes: &[u64], uri: &str) -> String {
    let longest = segments.iter().map(|s| s.duration).fold(1.0, f64::max).ceil();
    let mut out = format!(
        "#EXTM3U\n#EXT-X-VERSION:4\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-TARGETDURATION:{longest}\n"
    );
    let mut offset = 0;
    for (segment, size) in segments.iter().zip(sizes) {
        if segment.after_discontinuity {
            out.push_str("#EXT-X-DISCONTINUITY\n");
        }
        out.push_str(&format!("#EXTINF:{},\n#EXT-X-BYTERANGE:{size}@{offset}\n{uri}\n", segment.duration));
        offset += size;
    }
    out.push_str("#EXT-X-ENDLIST\n");
    out
}

/// Value of `name` in a tag's attribute list; commas inside quotes do not separate.
fn attribute<'a>(list: &'a str, name: &str) -> Option<&'a str> {
    let mut quoted = false;
    list.split(|c: char| {
        quoted ^= c == '"';
        c == ',' && !quoted
    })
    .filter_map(|pair| pair.split_once('='))
    .find(|(key, _)| key.trim() == name)
    .map(|(_, value)| value.trim().trim_matches('"'))
}

fn resolve(uri: &str, base: &Url) -> CoreResult<Url> {
    base.join(uri)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
        .ok_or_else(|| unsupported("a lista tem um endereço inválido"))
}

fn unsupported(reason: &str) -> CoreError {
    CoreError::Download(format!("não dá para baixar esta fonte: {reason}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://cdn.example.com/show/master").unwrap()
    }

    #[test]
    fn detects_playlists_by_type_or_extension() {
        let by_name = Url::parse("https://example.com/a/index.m3u8?token=a").unwrap();
        assert!(is_playlist(&by_name, None));
        assert!(is_playlist(&base(), Some("application/vnd.apple.mpegURL")));
        assert!(!is_playlist(&base(), Some("video/mp4")));
    }

    #[test]
    fn picks_the_best_variant() {
        let master = "#EXTM3U\n\
            #EXT-X-STREAM-INF:BANDWIDTH=276000,CODECS=\"avc1,mp4a\",RESOLUTION=640x360\nlow.m3u8\n\
            #EXT-X-STREAM-INF:CODECS=\"avc1,mp4a\",BANDWIDTH=2048000\n/hd.m3u8\n";
        let best = best_variant(master, &base()).unwrap().unwrap();
        assert_eq!(best.as_str(), "https://cdn.example.com/hd.m3u8");
        assert!(best_variant("#EXTM3U\n#EXTINF:4,\na.ts\n", &base()).unwrap().is_none());

        let split = "#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",URI=\"a.m3u8\"\n\
            #EXT-X-STREAM-INF:BANDWIDTH=1,AUDIO=\"a\"\nv.m3u8\n";
        assert!(best_variant(split, &base()).is_err());
    }

    #[test]
    fn refuses_what_would_not_play() {
        let refused = |text: &str| parse_media(text, &base()).is_err();
        assert!(refused("#EXTINF:4,\na.ts\n"));
        assert!(refused("#EXT-X-ENDLIST\n"));
        assert!(refused("#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\n#EXTINF:4,\na.ts\n#EXT-X-ENDLIST\n"));
        assert!(!refused("#EXT-X-KEY:METHOD=NONE\n#EXTINF:4,\na.ts\n#EXT-X-ENDLIST\n"));
    }

    #[test]
    fn local_playlist_points_into_the_joined_file() {
        let text = "#EXTINF:4.5,\na.ts\n#EXT-X-DISCONTINUITY\n#EXTINF:2,\nb.ts\n#EXT-X-ENDLIST\n";
        let media = parse_media(text, &base()).unwrap();
        let local = local_playlist(&media.segments, &[10, 7], "/media/x");
        assert!(local.contains("#EXT-X-TARGETDURATION:5\n"));
        assert!(local.contains("#EXTINF:4.5,\n#EXT-X-BYTERANGE:10@0\n/media/x\n#EXT-X-DISCONTINUITY\n"));
        assert!(local.contains("#EXT-X-BYTERANGE:7@10\n/media/x\n#EXT-X-ENDLIST\n"));
    }
}
