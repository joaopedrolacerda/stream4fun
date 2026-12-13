use reqwest::Url;
use stream4fun_core::addon::encode_uri_component;

const URI_ATTRIBUTE: &str = "URI=\"";

/// Whether a response is an HLS playlist rather than media bytes.
pub fn is_playlist(url: &Url, content_type: Option<&str>) -> bool {
    content_type.is_some_and(|ct| ct.to_ascii_lowercase().contains("mpegurl"))
        || url.path().to_ascii_lowercase().ends_with(".m3u8")
}

/// Points every address in the playlist (variants, segments, keys, init sections) back to
/// the local proxy. Relative addresses would otherwise resolve against our own server.
pub fn rewrite_playlist(playlist: &str, base: &Url) -> String {
    let mut out = String::with_capacity(playlist.len() * 2);
    for line in playlist.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            out.push_str(line);
        } else if trimmed.starts_with('#') {
            out.push_str(&rewrite_uri_attributes(trimmed, base));
        } else {
            out.push_str(&proxied(trimmed, base));
        }
        out.push('\n');
    }
    out
}

fn rewrite_uri_attributes(tag: &str, base: &Url) -> String {
    let mut out = String::with_capacity(tag.len());
    let mut rest = tag;
    while let Some((before, after)) = rest.split_once(URI_ATTRIBUTE) {
        let Some((uri, tail)) = after.split_once('"') else {
            break;
        };
        out.push_str(before);
        out.push_str(URI_ATTRIBUTE);
        out.push_str(&proxied(uri, base));
        out.push('"');
        rest = tail;
    }
    out.push_str(rest);
    out
}

/// Non-HTTP addresses (e.g. inline `data:` keys) are kept, since the proxy only serves HTTP.
fn proxied(uri: &str, base: &Url) -> String {
    match base.join(uri) {
        Ok(url) if matches!(url.scheme(), "http" | "https") => {
            format!("/api/proxy-stream?url={}", encode_uri_component(url.as_str()))
        }
        _ => uri.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://cdn.example.com/show/ep1/index.m3u8?token=a").unwrap()
    }

    #[test]
    fn detects_playlists_by_type_or_extension() {
        let no_extension = Url::parse("https://example.com/play/1").unwrap();
        assert!(is_playlist(&base(), None));
        assert!(is_playlist(&no_extension, Some("application/vnd.apple.mpegURL")));
        assert!(!is_playlist(&no_extension, Some("video/mp4")));
    }

    #[test]
    fn rewrites_segments_and_uri_attributes() {
        let input = "#EXTM3U\n\
            #EXT-X-KEY:METHOD=AES-128,URI=\"key.bin?x=1&y=2\",IV=0x1\n\
            #EXT-X-SESSION-KEY:METHOD=AES-128,URI=\"data:text/plain;base64,AAAA\"\n\
            #EXTINF:10,\n\
            seg1.ts\n\
            /root/seg2.ts\n\
            https://other.example.com/seg3.ts\n";
        let expected = "#EXTM3U\n\
            #EXT-X-KEY:METHOD=AES-128,URI=\"/api/proxy-stream?url=https%3A%2F%2Fcdn.example.com%2Fshow%2Fep1%2Fkey.bin%3Fx%3D1%26y%3D2\",IV=0x1\n\
            #EXT-X-SESSION-KEY:METHOD=AES-128,URI=\"data:text/plain;base64,AAAA\"\n\
            #EXTINF:10,\n\
            /api/proxy-stream?url=https%3A%2F%2Fcdn.example.com%2Fshow%2Fep1%2Fseg1.ts\n\
            /api/proxy-stream?url=https%3A%2F%2Fcdn.example.com%2Froot%2Fseg2.ts\n\
            /api/proxy-stream?url=https%3A%2F%2Fother.example.com%2Fseg3.ts\n";
        assert_eq!(rewrite_playlist(input, &base()), expected);
    }
}
