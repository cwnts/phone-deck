use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::Command;

use crate::config::{self, CONFIG_PORT, DECK_PORT};
use crate::platform;

static CONFIG_HTML: &str = include_str!("../Software/PC Deck Server/config.html");

#[derive(Clone)]
struct ConfigState {
    data_dir: PathBuf,
    ui_override: Option<PathBuf>,
}

#[derive(Deserialize)]
struct IconQuery {
    app: Option<String>,
    name: Option<String>,
}

#[derive(Deserialize)]
struct ActionBody {
    #[serde(rename = "do")]
    action: String,
    on: Option<bool>,
}

fn json_err(status: StatusCode, msg: &str) -> Response {
    (
        status,
        [(header::CACHE_CONTROL, "no-store")],
        Json(json!({ "error": msg })),
    )
        .into_response()
}

pub fn phone_state() -> Value {
    let Some(adb) = platform::find_adb() else {
        return json!({ "connected": false, "adb_missing": true });
    };
    let mut state_cmd = Command::new(&adb);
    state_cmd.arg("get-state");
    platform::hide_window(&mut state_cmd);
    let connected = state_cmd
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "device")
        .unwrap_or(false);
    if !connected {
        return json!({ "connected": false });
    }

    // Batch all 4 Android settings into ONE adb shell call (<40ms instead of ~500ms).
    let mut cmd = Command::new(&adb);
    cmd.args([
        "shell",
        "settings get system accelerometer_rotation; echo '---'; settings get system screen_brightness_mode; echo '---'; settings get system screen_brightness; echo '---'; settings get global policy_control",
    ]);
    platform::hide_window(&mut cmd);
    let out = cmd
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    let parts: Vec<&str> = out.split("---").map(str::trim).collect();
    let rot = parts.first().copied().unwrap_or("");
    let bmode = parts.get(1).copied().unwrap_or("");
    let bval = parts.get(2).copied().unwrap_or("");
    let pol = parts.get(3).copied().unwrap_or("");

    json!({
        "connected": true,
        "landscape_locked": rot == "0",
        "brightness_full": bmode == "0" && bval == "255",
        "bars_hidden": pol.contains("immersive"),
    })
}

fn do_action(data_dir: &std::path::Path, req: ActionBody) -> Result<Value, String> {
    let on = req.on.unwrap_or(false);
    match req.action.as_str() {
        "restart" => {
            platform::restart_service()?;
            Ok(json!({ "ok": true, "service_active": platform::service_active() }))
        }
        "reload_phone" => {
            let p = config::buttons_path(data_dir);
            if p.exists() {
                let raw = std::fs::read_to_string(&p).map_err(|e| e.to_string())?;
                std::fs::write(&p, raw).map_err(|e| e.to_string())?;
                config::invalidate_cache();
            }
            Ok(json!({ "ok": true }))
        }
        "reboot_phone" => {
            let adb = platform::find_adb().ok_or("adb not found")?;
            let mut cmd = Command::new(adb);
            cmd.arg("reboot");
            platform::hide_window(&mut cmd);
            let _ = cmd.output();
            Ok(json!({ "ok": true }))
        }
        "landscape" => {
            let adb = platform::find_adb().ok_or("adb not found")?;
            let args: &[&str] = if on {
                &[
                    "shell",
                    "wm fixed-to-user-rotation enabled && wm user-rotation lock 1",
                ]
            } else {
                &[
                    "shell",
                    "wm fixed-to-user-rotation default && wm user-rotation free",
                ]
            };
            let mut cmd = Command::new(adb);
            cmd.args(args);
            platform::hide_window(&mut cmd);
            let _ = cmd.output();
            Ok(json!({ "ok": true, "phone": phone_state() }))
        }
        "brightness" => {
            let adb = platform::find_adb().ok_or("adb not found")?;
            let script = if on {
                "settings put system screen_brightness_mode 0 && settings put system screen_brightness 255"
            } else {
                "settings put system screen_brightness_mode 1"
            };
            let mut cmd = Command::new(adb);
            cmd.args(["shell", script]);
            platform::hide_window(&mut cmd);
            let _ = cmd.output();
            Ok(json!({ "ok": true, "phone": phone_state() }))
        }
        "bars" => {
            let adb = platform::find_adb().ok_or("adb not found")?;
            let script = if on {
                "settings put global policy_control immersive.full=*"
            } else {
                "settings delete global policy_control"
            };
            let mut cmd = Command::new(adb);
            cmd.args(["shell", script]);
            platform::hide_window(&mut cmd);
            let _ = cmd.output();
            Ok(json!({ "ok": true, "phone": phone_state() }))
        }
        other => Err(format!("unknown action {other:?}")),
    }
}

async fn get_config_html(State(st): State<ConfigState>) -> Response {
    let html = if let Some(ref dir) = st.ui_override {
        std::fs::read_to_string(dir.join("config.html")).unwrap_or_else(|_| CONFIG_HTML.to_string())
    } else {
        CONFIG_HTML.to_string()
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(html))
        .unwrap()
}

async fn get_config(State(st): State<ConfigState>) -> Response {
    let dir = st.data_dir.clone();
    match tokio::task::spawn_blocking(move || config::read_raw_config(&dir)).await {
        Ok(Ok(val)) => (
            StatusCode::OK,
            [(header::CACHE_CONTROL, "no-store")],
            Json(val),
        )
            .into_response(),
        Ok(Err(e)) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

async fn post_config(State(st): State<ConfigState>, body: axum::body::Bytes) -> Response {
    let Ok(val) = serde_json::from_slice::<Value>(&body) else {
        return json_err(StatusCode::BAD_REQUEST, "Invalid JSON");
    };
    let dir = st.data_dir.clone();
    match tokio::task::spawn_blocking(move || config::write_raw_config(&dir, val)).await {
        Ok(Ok(())) => (StatusCode::OK, Json(json!({ "ok": true }))).into_response(),
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, &e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

async fn get_apps() -> Response {
    let apps = tokio::task::spawn_blocking(platform::list_apps)
        .await
        .unwrap_or_default();
    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, "no-store")],
        Json(apps),
    )
        .into_response()
}

async fn get_info(State(st): State<ConfigState>) -> Response {
    let dir = st.data_dir.clone();
    let res = tokio::task::spawn_blocking(move || {
        let tok = config::load_or_create_token(&dir).unwrap_or_default();
        let ip = platform::lan_ip();
        let pair_url = format!("http://{ip}:{DECK_PORT}/pair?t={tok}");
        json!({
            "ip": ip,
            "port": DECK_PORT,
            "pair_url": pair_url,
            "service_active": platform::service_active(),
            "phone": phone_state(),
        })
    })
    .await
    .unwrap_or_else(|_| json!({}));

    (
        StatusCode::OK,
        [(header::CACHE_CONTROL, "no-store")],
        Json(res),
    )
        .into_response()
}

async fn get_icon(Query(q): Query<IconQuery>) -> Response {
    let (target, is_app) = if let Some(app) = q.app.filter(|s| !s.is_empty()) {
        (app, true)
    } else if let Some(name) = q.name.filter(|s| !s.is_empty()) {
        (name, false)
    } else {
        return json_err(StatusCode::NOT_FOUND, "no icon");
    };
    let loaded = tokio::task::spawn_blocking(move || {
        platform::load_icon(&target, is_app, config::APP_THEMES)
    })
    .await
    .ok()
    .flatten();

    match loaded {
        Some(ico) => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, ico.content_type)
            .header(header::CACHE_CONTROL, "private, max-age=3600")
            .body(Body::from(ico.bytes))
            .unwrap(),
        None => json_err(StatusCode::NOT_FOUND, "no icon"),
    }
}

async fn get_qr(State(st): State<ConfigState>) -> Response {
    let dir = st.data_dir.clone();
    let png = tokio::task::spawn_blocking(move || {
        let tok = config::load_or_create_token(&dir)?;
        let url = format!("http://{}:{DECK_PORT}/pair?t={tok}", platform::lan_ip());
        crate::qr::qr_png(&url)
    })
    .await;

    match png {
        Ok(Ok(bytes)) => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "image/png")
            .header(header::CACHE_CONTROL, "no-store")
            .body(Body::from(bytes))
            .unwrap(),
        Ok(Err(e)) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

async fn post_action(State(st): State<ConfigState>, body: axum::body::Bytes) -> Response {
    let Ok(req) = serde_json::from_slice::<ActionBody>(&body) else {
        return json_err(StatusCode::BAD_REQUEST, "Invalid JSON");
    };
    let dir = st.data_dir.clone();
    match tokio::task::spawn_blocking(move || do_action(&dir, req)).await {
        Ok(Ok(val)) => (StatusCode::OK, Json(val)).into_response(),
        Ok(Err(e)) => json_err(StatusCode::BAD_REQUEST, &e),
        Err(e) => json_err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

fn config_already_running(port: u16) -> bool {
    ureq::get(&format!("http://127.0.0.1:{port}/api/config"))
        .timeout(std::time::Duration::from_millis(600))
        .call()
        .is_ok_and(|r| {
            r.status() == 200
                && r.into_string()
                    .is_ok_and(|s| s.contains("\"pages\""))
        })
}

pub async fn run_configurator(no_browser: bool, ui_override: Option<PathBuf>) -> Result<(), String> {
    let data_dir = config::data_dir();
    config::ensure_default_buttons(&data_dir)?;
    let _ = config::load_or_create_token(&data_dir)?;

    platform::warm_caches();

    let state = ConfigState {
        data_dir: data_dir.clone(),
        ui_override,
    };
    let app = Router::new()
        .route("/", get(get_config_html))
        .route("/api/config", get(get_config).post(post_config))
        .route("/api/apps", get(get_apps))
        .route("/api/info", get(get_info))
        .route("/api/icon", get(get_icon))
        .route("/api/qr", get(get_qr))
        .route("/api/action", post(post_action))
        .with_state(state);

    let (listener, port) = match tokio::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], CONFIG_PORT))).await {
        Ok(l) => (Some(l), CONFIG_PORT),
        Err(_) if config_already_running(CONFIG_PORT) => (None, CONFIG_PORT),
        Err(_) => {
            let l = tokio::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0)))
                .await
                .map_err(|e| format!("bind failed: {e}"))?;
            let p = l.local_addr().unwrap().port();
            (Some(l), p)
        }
    };

    let url = format!("http://127.0.0.1:{port}/");

    if let Some(l) = listener {
        let srv = tokio::spawn(async move {
            let _ = axum::serve(l, app).await;
        });

        if no_browser {
            println!("{url}");
            tokio::signal::ctrl_c().await.ok();
            srv.abort();
            return Ok(());
        }

        let dir_clone = data_dir.clone();
        let url_clone = url.clone();
        let _ = tokio::task::spawn_blocking(move || {
            platform::open_config_window(&url_clone, &dir_clone);
        })
        .await;
        srv.abort();
        Ok(())
    } else {
        if no_browser {
            println!("{url}");
        } else {
            platform::open_config_window(&url, &data_dir);
        }
        Ok(())
    }
}
