//! Keeps other websites open in the user's browser away from the local API, which exposes
//! addon addresses (with personal codes) and can change the user's data.

use crate::{AppState, Access};
use axum::{
    extract::{Request, State},
    http::{header, uri::Authority, HeaderMap, Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};

pub async fn only_own_page(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    if is_allowed(&state.access, request.method(), request.headers()) {
        next.run(request).await
    } else {
        (StatusCode::FORBIDDEN, "request from another site refused").into_response()
    }
}

fn is_allowed(access: &Access, method: &Method, headers: &HeaderMap) -> bool {
    is_known_host(access, headers) && !is_from_another_site(method, headers)
}

/// A hostile domain can be pointed at this computer (DNS rebinding); its name shows up here.
/// Plain IP addresses cannot be faked that way, so only names need to be allowed one by one.
fn is_known_host(access: &Access, headers: &HeaderMap) -> bool {
    let host = text(headers, header::HOST.as_str())
        .and_then(|value| value.parse::<Authority>().ok());
    host.is_some_and(|authority| {
        let name = authority.host().trim_matches(['[', ']']);
        name == "localhost"
            || name.parse::<std::net::IpAddr>().is_ok()
            || access.allows_host(name)
    })
}

/// Programs other than browsers send none of these headers and are let through.
fn is_from_another_site(method: &Method, headers: &HeaderMap) -> bool {
    let opening_the_page =
        method == Method::GET && text(headers, "sec-fetch-mode") == Some("navigate");
    let fetched_elsewhere =
        matches!(text(headers, "sec-fetch-site"), Some("cross-site" | "same-site"));
    let foreign_origin = text(headers, header::ORIGIN.as_str()).is_some_and(|origin| {
        let site = origin.strip_prefix("https://").or_else(|| origin.strip_prefix("http://"));
        site != text(headers, header::HOST.as_str())
    });
    foreign_origin || (fetched_elsewhere && !opening_the_page)
}

fn text<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allowed(method: Method, pairs: &[(&'static str, &'static str)]) -> bool {
        let headers = pairs
            .iter()
            .map(|(name, value)| (name.parse().unwrap(), value.parse().unwrap()))
            .collect();
        let access = Access::new(None, vec!["filmes.exemplo.com".into()]);
        is_allowed(&access, &method, &headers)
    }

    #[test]
    fn accepts_the_app_itself_and_local_programs() {
        for host in ["localhost:8765", "127.0.0.1:8765", "[::1]:8765", "192.168.0.10:8765"] {
            assert!(allowed(Method::GET, &[("host", host)]), "{host}");
        }
        let own_page = [
            ("host", "localhost:8765"),
            ("origin", "http://localhost:8765"),
            ("sec-fetch-site", "same-origin"),
        ];
        assert!(allowed(Method::POST, &own_page));
    }

    #[test]
    fn refuses_other_sites_but_allows_links_to_the_app() {
        let host = ("host", "localhost:8765");
        assert!(!allowed(Method::GET, &[host, ("origin", "https://evil.example")]));
        assert!(!allowed(Method::GET, &[host, ("origin", "null")]));
        assert!(!allowed(Method::GET, &[host, ("origin", "http://localhost:3000")]));
        assert!(!allowed(Method::GET, &[host, ("sec-fetch-site", "cross-site")]));

        let link = [host, ("sec-fetch-site", "cross-site"), ("sec-fetch-mode", "navigate")];
        assert!(allowed(Method::GET, &link));
        assert!(!allowed(Method::POST, &link));
    }

    #[test]
    fn accepts_configured_domain_behind_an_https_proxy() {
        let proxied = [
            ("host", "filmes.exemplo.com"),
            ("origin", "https://filmes.exemplo.com"),
            ("sec-fetch-site", "same-origin"),
        ];
        assert!(allowed(Method::POST, &proxied));
    }

    #[test]
    fn refuses_domains_pointed_at_this_computer() {
        assert!(!allowed(Method::GET, &[("host", "evil.example:8765")]));
        assert!(!allowed(Method::GET, &[("host", "localhost.evil.example")]));
        assert!(!allowed(Method::GET, &[]));
    }
}
