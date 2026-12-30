use axum::body::Body;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};

use crate::config::{self, DECK_PORT};
use crate::platform;

static INDEX_HTML: &str = include_str!("../Software/PC Deck Server/index.html");
static FONT_TTF: &[u8] = include_bytes!("../assets/FiraSansCondensed-Medium.ttf");
static APP_ICON_PNG: &[u8] = include_bytes!("../Software/iOS App/Resources/Assets.xcassets/AppIcon.appiconset/icon-1024.png");

#[derive(Clone)]
struct AppState {
    data_dir: PathBuf,
    token: String,
    ui_override: Option<PathBuf>,
    landscape_check: Arc<Mutex<bool>>,
}

#[derive(Deserialize)]
struct PairQuery {
    t: Option<String>,
}

#[derive(Deserialize)]
struct PressBody {
    id: Option<usize>,
    rev: Option<String>,
}

#[derive(Deserialize)]
struct SystemBody {
    set: String,
    value: Option<i64>,
}

#[derive(Deserialize)]
struct SpotifyBody {
    #[serde(rename = "do")]
    action: String,
}

fn paired(headers: &HeaderMap, token: &str) -> bool {
    let Some(raw) = headers.get(header::COOKIE).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    raw.split(';').any(|part| {
        part.trim()
            .strip_prefix("deck=")
            .is_some_and(|val| config::tokens_equal(val, token))
    })
}

fn pair_cookie(token: &str) -> HeaderValue {
    HeaderValue::from_str(&format!(
        "deck={token}; Path=/; Max-Age=31536000; HttpOnly; SameSite=Lax"
    ))
    .unwrap()
}

fn json_error(status: StatusCode, msg: &str) -> Response {
    (
        status,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({ "error": msg })),
    )
        .into_response()
}

fn unauthorized() -> Response {
    json_error(StatusCode::UNAUTHORIZED, "Not paired")
}

fn maybe_ensure_landscape(state: &AppState, headers: &HeaderMap) {
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if host.starts_with("127.0.0.1") || host.starts_with("localhost") {
        return;
    }
    let flag = state.landscape_check.clone();
    {
        let mut g = flag.lock().unwrap();
        if *g {
            return;
        }
        *g = true;
    }
    std::thread::spawn(move || {
        if let Some(adb) = platform::find_adb() {
            for _ in 0..3 {
                let st = Command::new(&adb)
                    .arg("get-state")
                    .output()
                    .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                    .unwrap_or_default();
                if st == "device" {
                    let out = Command::new(&adb)
                        .args([
                            "shell",
                            "settings get system accelerometer_rotation; echo '|'; settings get system user_rotation",
                        ])
                        .output()
                        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
                        .unwrap_or_default();
                    let parts: Vec<&str> = out.split('|').map(str::trim).collect();
                    if parts.len() == 2 && parts[0] == "0" && parts[1] != "1" {
                        let _ = Command::new(&adb)
                            .args(["shell", "wm", "fixed-to-user-rotation", "enabled"])
                            .output();
                        let _ = Command::new(&adb)
                            .args(["shell", "wm", "user-rotation", "lock", "1"])
                            .output();
                    }
                    break;
                }
                std::thread::sleep(std::time::Duration::from_secs(2));
            }
        }
        *flag.lock().unwrap() = false;
    });
}

async fn get_pair(
    State(st): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<PairQuery>,
) -> Response {
    let given = q.t.as_deref().unwrap_or("");
    if !config::tokens_equal(given, &st.token) {
        return (
            StatusCode::FORBIDDEN,
            "This link is out of date. Scan the QR code on the PC again.",
        )
            .into_response();
    }
    maybe_ensure_landscape(&st, &headers);
    let rev = config::file_rev(&config::buttons_path(&st.data_dir))
        .map(|(_, _, r)| r)
        .unwrap_or_else(|_| "1".into());
    Response::builder()
        .status(StatusCode::SEE_OTHER)
        .header(header::LOCATION, format!("/?v={rev}"))
        .header(header::SET_COOKIE, pair_cookie(&st.token))
        .header(header::CONTENT_TYPE, "text/plain")
        .body(Body::empty())
        .unwrap()
}

async fn get_index(State(st): State<AppState>, headers: HeaderMap) -> Response {
    let html = if let Some(ref dir) = st.ui_override {
        std::fs::read_to_string(dir.join("index.html")).unwrap_or_else(|_| INDEX_HTML.to_string())
    } else {
        INDEX_HTML.to_string()
    };
    let mut resp = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store");
    if paired(&headers, &st.token) {
        resp = resp.header(header::SET_COOKIE, pair_cookie(&st.token));
    }
    resp.body(Body::from(html)).unwrap()
}

async fn get_font() -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "font/ttf")
        .header(header::CACHE_CONTROL, "private, max-age=604800")
        .body(Body::from(FONT_TTF))
        .unwrap()
}

async fn get_manifest() -> Response {
    let manifest = json!({
        "name": "Phone Deck",
        "short_name": "Phone Deck",
        "start_url": "/",
        "display": "standalone",
        "orientation": "landscape",
        "background_color": "#0a0607",
        "theme_color": "#0a0607",
        "icons": [{
            "src": "/apple-touch-icon.png",
            "sizes": "1024x1024",
            "type": "image/png"
        }]
    });
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/manifest+json")
        .header(header::CACHE_CONTROL, "private, max-age=86400")
        .body(Body::from(manifest.to_string()))
        .unwrap()
}

async fn get_touch_icon() -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "image/png")
        .header(header::CACHE_CONTROL, "private, max-age=604800")
        .body(Body::from(APP_ICON_PNG))
        .unwrap()
}

async fn get_deck(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if !paired(&headers, &st.token) {
        return unauthorized();
    }
    maybe_ensure_landscape(&st, &headers);
    let dir = st.data_dir.clone();
    match tokio::task::spawn_blocking(move || config::load_deck(&dir)).await {
        Ok(Ok(loaded)) => (
            StatusCode::OK,
            [(header::CACHE_CONTROL, "no-store")],
            Json(loaded.payload),
        )
            .into_response(),
        Ok(Err(e)) => json_error(StatusCode::BAD_REQUEST, &e),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

async fn get_rev(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if !paired(&headers, &st.token) {
        return unauthorized();
    }
    match config::file_rev(&config::buttons_path(&st.data_dir)) {
        Ok((_, _, rev)) => (
            StatusCode::OK,
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({ "rev": rev })),
        )
            .into_response(),
        Err(e) => json_error(StatusCode::BAD_REQUEST, &e),
    }
}

async fn get_stats(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if !paired(&headers, &st.token) {
        return unauthorized();
    }
    let rev = config::file_rev(&config::buttons_path(&st.data_dir))
        .map(|(_, _, r)| r)
        .unwrap_or_default();
    match tokio::task::spawn_blocking(move || platform::collect_stats(rev)).await {
        Ok(payload) => (
            StatusCode::OK,
            [(header::CACHE_CONTROL, "no-store")],
            Json(payload),
        )
            .into_response(),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

async fn get_system(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if !paired(&headers, &st.token) {
        return unauthorized();
    }
    let rev = config::file_rev(&config::buttons_path(&st.data_dir))
        .map(|(_, _, r)| r)
        .unwrap_or_default();
    match tokio::task::spawn_blocking(platform::system_state).await {
        Ok(ctl) => (
            StatusCode::OK,
            [(header::CACHE_CONTROL, "no-store")],
            Json(json!({
                "volume": ctl.volume,
                "sound_muted": ctl.sound_muted,
                "mic_muted": ctl.mic_muted,
                "brightness": ctl.brightness,
                "rev": rev,
            })),
        )
            .into_response(),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

async fn get_spotify(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if !paired(&headers, &st.token) {
        return unauthorized();
    }
    let sp = platform::media_state().await;
    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, "no-store")],
        Json(sp),
    )
        .into_response()
}

async fn get_spotify_art(State(st): State<AppState>, headers: HeaderMap) -> Response {
    if !paired(&headers, &st.token) {
        return unauthorized();
    }
    match platform::media_art().await {
        Some((bytes, ctype)) => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, ctype)
            .header(header::CACHE_CONTROL, "private, max-age=604800")
            .body(Body::from(bytes))
            .unwrap(),
        None => json_error(StatusCode::NOT_FOUND, "No art"),
    }
}

async fn get_icon(
    State(st): State<AppState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<usize>,
) -> Response {
    if !paired(&headers, &st.token) {
        return unauthorized();
    }
    let dir = st.data_dir.clone();
    let res = tokio::task::spawn_blocking(move || {
        let loaded = config::load_deck(&dir).ok()?;
        let key = loaded.keys.get(id)?.clone();
        if key.icon.is_empty() && key.app.is_none() {
            return None;
        }
        let target = if key.icon.is_empty() {
            key.app.clone().unwrap_or_default()
        } else {
            key.icon.clone()
        };
        let is_app = key.app.is_some() && key.icon.is_empty();
        platform::load_icon(&target, is_app, &key.themes)
            .or_else(|| key.app.as_deref().and_then(|a| platform::load_icon(a, true, &key.themes)))
    })
    .await
    .ok()
    .flatten();

    match res {
        Some(ico) => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, ico.content_type)
            .header(header::CACHE_CONTROL, "private, max-age=604800")
            .body(Body::from(ico.bytes))
            .unwrap(),
        None => json_error(StatusCode::NOT_FOUND, "Not found"),
    }
}

async fn post_press(
    State(st): State<AppState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if !paired(&headers, &st.token) {
        return unauthorized();
    }
    let Ok(req) = serde_json::from_slice::<PressBody>(&body) else {
        return json_error(StatusCode::BAD_REQUEST, "Invalid JSON");
    };
    let dir = st.data_dir.clone();
    let loaded = match tokio::task::spawn_blocking(move || config::load_deck(&dir)).await {
        Ok(Ok(l)) => l,
        Ok(Err(e)) => return json_error(StatusCode::BAD_REQUEST, &e),
        Err(e) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    };
    if req.rev.as_deref() != Some(loaded.rev.as_str()) {
        return json_error(StatusCode::CONFLICT, "The buttons changed. Reloading.");
    }
    let Some(id) = req.id else {
        return json_error(StatusCode::BAD_REQUEST, "Missing button id");
    };
    let Some(key) = loaded.keys.get(id).cloned() else {
        return json_error(StatusCode::BAD_REQUEST, "No such button");
    };
    let result = tokio::task::spawn_blocking(move || {
        if let Some(ref combos) = key.keys {
            platform::press_keys(combos)
        } else if let Some(ref app) = key.app {
            platform::launch_app(app)
        } else if let Some(ref run) = key.run {
            platform::launch_command(run)
        } else {
            Err("Button has no action".into())
        }
    })
    .await;

    match result {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({}))).into_response(),
        Ok(Err(e)) => json_error(StatusCode::BAD_REQUEST, &e),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

async fn post_system(
    State(st): State<AppState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if !paired(&headers, &st.token) {
        return unauthorized();
    }
    let Ok(req) = serde_json::from_slice::<SystemBody>(&body) else {
        return json_error(StatusCode::BAD_REQUEST, "Invalid JSON");
    };
    let res = tokio::task::spawn_blocking(move || -> Result<_, String> {
        platform::set_control(&req.set, req.value)?;
        Ok(platform::system_state())
    })
    .await;

    match res {
        Ok(Ok(ctl)) => (StatusCode::OK, Json(ctl)).into_response(),
        Ok(Err(e)) => json_error(StatusCode::BAD_REQUEST, &e),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

async fn post_spotify(
    State(st): State<AppState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if !paired(&headers, &st.token) {
        return unauthorized();
    }
    let Ok(req) = serde_json::from_slice::<SpotifyBody>(&body) else {
        return json_error(StatusCode::BAD_REQUEST, "Invalid JSON");
    };
    match platform::media_action(&req.action).await {
        Ok(()) => (StatusCode::OK, Json(json!({}))).into_response(),
        Err(e) => json_error(StatusCode::BAD_REQUEST, &e),
    }
}

pub fn build_router(data_dir: PathBuf, token: String, ui_override: Option<PathBuf>) -> Router {
    let state = AppState {
        data_dir,
        token,
        ui_override,
        landscape_check: Arc::new(Mutex::new(false)),
    };
    Router::new()
        .route("/pair", get(get_pair))
        .route("/", get(get_index))
        .route("/font", get(get_font))
        .route("/manifest.webmanifest", get(get_manifest))
        .route("/apple-touch-icon.png", get(get_touch_icon))
        .route("/deck", get(get_deck))
        .route("/rev", get(get_rev))
        .route("/stats", get(get_stats))
        .route("/system", get(get_system).post(post_system))
        .route("/spotify", get(get_spotify).post(post_spotify))
        .route("/spotify/art", get(get_spotify_art))
        .route("/icon/{id}", get(get_icon))
        .route("/press", post(post_press))
        .with_state(state)
}

pub async fn run_server(quiet: bool, ui_override: Option<PathBuf>) -> Result<(), String> {
    let data_dir = config::data_dir();
    config::ensure_default_buttons(&data_dir)?;
    config::load_deck(&data_dir)?;
    let token = config::load_or_create_token(&data_dir)?;

    #[cfg(target_os = "linux")]
    platform::warm_keyboard();
    platform::warm_caches();

    let app = build_router(data_dir.clone(), token.clone(), ui_override);
    let addr: SocketAddr = ([0, 0, 0, 0], DECK_PORT).into();
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .map_err(|e| format!("failed to bind {addr}: {e}"))?;

    if !quiet {
        let link = format!("http://{}:{DECK_PORT}/pair?t={token}", platform::lan_ip());
        println!("{}", crate::qr::qr_ansi(&link));
        println!("Phone Deck server listening on {addr}");
        println!("Pair link:\n{link}\n");
    }

    axum::serve(listener, app)
        .await
        .map_err(|e| format!("server error: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "phone-deck-test-{}-{}",
            tag,
            std::process::id()
        ));
        let _ = fs_remove_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }
    fn fs_remove_all(p: &PathBuf) -> std::io::Result<()> {
        if p.exists() {
            std::fs::remove_dir_all(p)
        } else {
            Ok(())
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn pairing_and_auth_checks() {
        let dir = temp_dir("auth");
        std::fs::write(
            dir.join("buttons.json"),
            r#"{"theme":{"preset":"cyan","style":"neon","cols":4},"pages":{"Apps":[{"label":"Copy","keys":"ctrl+c"}]},"media":[],"macros":[]}"#,
        )
        .unwrap();
        let app = build_router(dir.clone(), "secret123".into(), None);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let base = format!("http://127.0.0.1:{port}");
        let res = tokio::task::spawn_blocking(move || {
            let unauth = http_req("GET", &format!("{base}/deck"), None, None);
            let bad_pair = http_req("GET", &format!("{base}/pair?t=wrong"), None, None);
            let ok_rev = http_req("GET", &format!("{base}/rev"), Some("deck=secret123"), None);
            let ok_deck = http_req("GET", &format!("{base}/deck"), Some("deck=secret123"), None);
            let ok_manifest = http_req("GET", &format!("{base}/manifest.webmanifest"), None, None);
            let ok_icon = http_req("GET", &format!("{base}/apple-touch-icon.png"), None, None);
            let bad_press = http_req("POST", &format!("{base}/press"), Some("deck=secret123"), Some(r#"{"id":999,"rev":"bad"}"#));
            (unauth, bad_pair, ok_rev, ok_deck, ok_manifest, ok_icon, bad_press)
        })
        .await
        .unwrap();

        assert_eq!(res.0 .0, 401);
        assert_eq!(res.1 .0, 403);
        assert_eq!(res.2 .0, 200);
        assert!(res.2 .1.contains("\"rev\""));
        assert_eq!(res.3 .0, 200);
        assert!(res.3 .1.contains("\"cyan\""));
        assert!(res.3 .1.contains("\"neon\""));
        assert_eq!(res.4 .0, 200);
        assert!(res.4 .1.contains("\"Phone Deck\""));
        assert_eq!(res.5 .0, 200);
        assert_eq!(res.6 .0, 409);

        srv.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn http_req(method: &str, url: &str, cookie: Option<&str>, body: Option<&str>) -> (u16, String) {
        let mut req = if method == "POST" {
            ureq::post(url)
        } else {
            ureq::get(url)
        };
        if let Some(c) = cookie {
            req = req.set("Cookie", c);
        }
        let resp = if let Some(b) = body {
            req.set("Content-Type", "application/json").send_string(b)
        } else {
            req.call()
        };
        match resp {
            Ok(r) => (r.status(), r.into_string().unwrap_or_default()),
            Err(ureq::Error::Status(code, r)) => (code, r.into_string().unwrap_or_default()),
            Err(e) => panic!("request error: {e}"),
        }
    }
}
