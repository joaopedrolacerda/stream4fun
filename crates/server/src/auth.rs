//! Password login, required when the app is open to the network.

use crate::AppState;
use axum::{
    extract::{Request, State},
    http::{header, HeaderMap, StatusCode},
    middleware::Next,
    response::{Html, IntoResponse, Redirect, Response},
    Form,
};
use serde::Deserialize;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;
use uuid::Uuid;

const COOKIE: &str = "s4f_session";
const SESSION_LIFETIME: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// Served one at a time, so guessing is limited to about one attempt per second overall.
const FAILED_LOGIN_DELAY: Duration = Duration::from_secs(1);
const PUBLIC_PATHS: &[&str] = &["/login", "/api/health"];

/// Who may reach the app. The default allows this computer only, with no password.
#[derive(Default)]
pub struct Access {
    password: Option<String>,
    allowed_hosts: Vec<String>,
    /// Kept in memory: restarting the app signs everyone out.
    sessions: Mutex<HashMap<String, Instant>>,
    failed_logins: Mutex<()>,
}

impl Access {
    pub fn new(password: Option<String>, allowed_hosts: Vec<String>) -> Self {
        Self { password, allowed_hosts, ..Self::default() }
    }

    pub fn requires_login(&self) -> bool {
        self.password.is_some()
    }

    pub(crate) fn allows_host(&self, name: &str) -> bool {
        self.allowed_hosts.iter().any(|allowed| allowed.eq_ignore_ascii_case(name))
    }

    async fn open_session(&self) -> String {
        let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let mut sessions = self.sessions.lock().await;
        sessions.retain(|_, started| started.elapsed() < SESSION_LIFETIME);
        sessions.insert(token.clone(), Instant::now());
        token
    }

    async fn is_signed_in(&self, headers: &HeaderMap) -> bool {
        let Some(token) = session_token(headers) else {
            return false;
        };
        let sessions = self.sessions.lock().await;
        sessions.get(token).is_some_and(|started| started.elapsed() < SESSION_LIFETIME)
    }
}

pub async fn require_login(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    let path = request.uri().path();
    if !state.access.requires_login()
        || PUBLIC_PATHS.contains(&path)
        || state.access.is_signed_in(request.headers()).await
    {
        return next.run(request).await;
    }
    if path == "/" {
        return Redirect::to("/login").into_response();
    }
    (StatusCode::UNAUTHORIZED, "login required").into_response()
}

pub async fn login_page() -> Html<String> {
    Html(render_page(""))
}

#[derive(Deserialize)]
pub struct LoginForm {
    password: String,
}

pub async fn login(
    State(state): State<AppState>,
    headers: HeaderMap,
    Form(form): Form<LoginForm>,
) -> Response {
    let correct = match &state.access.password {
        Some(password) => same_text(password, &form.password),
        None => true,
    };
    if !correct {
        let _turn = state.access.failed_logins.lock().await;
        tokio::time::sleep(FAILED_LOGIN_DELAY).await;
        tracing::warn!("failed login attempt");
        let page = render_page("Senha incorreta. Tente de novo.");
        return (StatusCode::UNAUTHORIZED, Html(page)).into_response();
    }
    let token = state.access.open_session().await;
    let cookie = session_cookie(&token, SESSION_LIFETIME.as_secs(), is_https(&headers));
    ([(header::SET_COOKIE, cookie)], Redirect::to("/")).into_response()
}

pub async fn logout(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Some(token) = session_token(&headers) {
        state.access.sessions.lock().await.remove(token);
    }
    let cookie = session_cookie("", 0, is_https(&headers));
    ([(header::SET_COOKIE, cookie)], Redirect::to("/login")).into_response()
}

fn render_page(error: &str) -> String {
    include_str!("login.html").replace("{{error}}", error)
}

fn session_cookie(token: &str, max_age: u64, https: bool) -> String {
    let secure = if https { "; Secure" } else { "" };
    format!("{COOKIE}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}{secure}")
}

/// Reverse proxies terminate HTTPS and tell the original scheme in this header.
fn is_https(headers: &HeaderMap) -> bool {
    headers.get("x-forwarded-proto").is_some_and(|proto| proto == "https")
}

fn session_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == COOKIE)
        .map(|(_, token)| token)
}

/// Compares every byte so the time taken does not reveal how much of a guess was right.
fn same_text(expected: &str, given: &str) -> bool {
    let (expected, given) = (expected.as_bytes(), given.as_bytes());
    let difference = expected
        .iter()
        .enumerate()
        .fold(0, |acc, (i, byte)| acc | (byte ^ given.get(i).copied().unwrap_or(0)));
    difference == 0 && expected.len() == given.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_passwords() {
        assert!(same_text("segredo-1", "segredo-1"));
        assert!(!same_text("segredo-1", "segredo-2"));
        assert!(!same_text("segredo-1", "segredo-11"));
        assert!(!same_text("segredo-1", "segredo-1\0"));
        assert!(!same_text("segredo-1", ""));
    }

    #[test]
    fn finds_the_session_among_other_cookies() {
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, "a=1; s4f_session=abc; b=2".parse().unwrap());
        assert_eq!(session_token(&headers), Some("abc"));
    }
}
