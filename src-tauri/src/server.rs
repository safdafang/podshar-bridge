use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::header::{
    ACCESS_CONTROL_ALLOW_HEADERS, ACCESS_CONTROL_ALLOW_METHODS, ACCESS_CONTROL_ALLOW_ORIGIN,
    ACCESS_CONTROL_MAX_AGE, HOST, ORIGIN, VARY,
};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};
use tokio::net::TcpListener;
use url::Url;

use crate::model::{is_podshar_host, now_ms, Track, UpdatePayload};
use crate::state::AppState;

pub const PORT: u16 = 3001;
const BIND_RETRY: Duration = Duration::from_secs(5);
const BODY_LIMIT: usize = 16 * 1024;

pub async fn run(app: AppHandle) {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, PORT));
    let state = app.state::<AppState>();
    let mut warned = false;
    loop {
        match TcpListener::bind(addr).await {
            Ok(listener) => {
                log::info!("bridge listening on http://{addr}");
                warned = false;
                state.set_port_busy(&app, false);
                if let Err(e) = axum::serve(listener, router(app.clone())).await {
                    log::error!("bridge server stopped: {e}");
                }
            }
            Err(e) => {
                if !warned {
                    log::warn!(
                        "cannot bind {addr}: {e}; retrying every {}s",
                        BIND_RETRY.as_secs()
                    );
                    warned = true;
                }
                state.set_port_busy(&app, true);
            }
        }
        tokio::time::sleep(BIND_RETRY).await;
    }
}

fn router(app: AppHandle) -> Router {
    Router::new()
        .route("/update", post(update))
        .route("/health", get(health))
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
        .layer(middleware::from_fn(guard))
        .with_state(app)
}

async fn update(State(app): State<AppHandle>, Json(payload): Json<UpdatePayload>) -> StatusCode {
    let track = (!payload.clear).then(|| Track::from_payload(payload, now_ms()));
    app.state::<AppState>().set_track(&app, track);
    StatusCode::NO_CONTENT
}

async fn health(State(app): State<AppHandle>) -> Json<Value> {
    Json(json!({
        "app": "podshar",
        "version": env!("CARGO_PKG_VERSION"),
        "discord": app.state::<AppState>().discord_online(),
    }))
}

async fn guard(req: Request, next: Next) -> Response {
    if !host_allowed(req.headers()) {
        return StatusCode::MISDIRECTED_REQUEST.into_response();
    }
    let origin = req.headers().get(ORIGIN).cloned();
    if let Some(o) = &origin {
        if !o.to_str().is_ok_and(origin_allowed) {
            log::warn!("rejected request from origin {o:?}");
            return StatusCode::FORBIDDEN.into_response();
        }
    }

    let mut res = if req.method() == Method::OPTIONS {
        StatusCode::NO_CONTENT.into_response()
    } else {
        next.run(req).await
    };

    if let Some(o) = origin {
        let h = res.headers_mut();
        h.insert(ACCESS_CONTROL_ALLOW_ORIGIN, o);
        h.insert(VARY, HeaderValue::from_static("Origin"));
        h.insert(
            ACCESS_CONTROL_ALLOW_METHODS,
            HeaderValue::from_static("GET, POST, OPTIONS"),
        );
        h.insert(
            ACCESS_CONTROL_ALLOW_HEADERS,
            HeaderValue::from_static("content-type"),
        );
        h.insert(ACCESS_CONTROL_MAX_AGE, HeaderValue::from_static("7200"));
        h.insert(
            "access-control-allow-private-network",
            HeaderValue::from_static("true"),
        );
    }
    res
}

fn host_allowed(headers: &HeaderMap) -> bool {
    let Some(host) = headers.get(HOST).and_then(|h| h.to_str().ok()) else {
        return false;
    };
    let (name, port) = host.rsplit_once(':').unwrap_or((host, ""));
    matches!(name, "127.0.0.1" | "localhost") && port == PORT.to_string()
}

fn origin_allowed(origin: &str) -> bool {
    let Ok(url) = Url::parse(origin) else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    match url.scheme() {
        "https" => is_podshar_host(host),
        "http" => host == "localhost" || host == "127.0.0.1",
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins() {
        assert!(origin_allowed("https://podshar.com"));
        assert!(origin_allowed("https://ru.podshar.com"));
        assert!(origin_allowed("http://localhost:5173"));
        assert!(!origin_allowed("https://evil.com"));
        assert!(!origin_allowed("https://podshar.com.evil.com"));
        assert!(!origin_allowed("https://evilpodshar.com"));
        assert!(!origin_allowed("http://podshar.com"));
        assert!(!origin_allowed("null"));
    }

    #[test]
    fn hosts() {
        let mut h = HeaderMap::new();
        for (v, ok) in [
            ("127.0.0.1:3001", true),
            ("localhost:3001", true),
            ("evil.com:3001", false),
            ("127.0.0.1", false),
            ("127.0.0.1:3002", false),
        ] {
            h.insert(HOST, HeaderValue::from_static(v));
            assert_eq!(host_allowed(&h), ok, "{v}");
        }
    }
}
