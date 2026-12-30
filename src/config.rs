use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;
use subtle::ConstantTimeEq;

use crate::platform;

pub const DECK_PORT: u16 = 8765;
pub const CONFIG_PORT: u16 = 8766;

pub const APP_THEMES: &[&str] = &[
    "KanadaIcons",
    "hicolor",
    "breeze-dark",
    "breeze",
    "Papirus",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ThemeConfig {
    pub preset: String,
    pub style: String,
    pub accent: String,
    pub bg: String,
    pub panel: String,
    pub text: String,
    pub radius: String,
    pub cols: u8,
    pub glow: bool,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            preset: "crimson".into(),
            style: "glass".into(),
            accent: "#e11d36".into(),
            bg: "#0a0607".into(),
            panel: "#170e11".into(),
            text: "#f4ebed".into(),
            radius: "rounded".into(),
            cols: 5,
            glow: true,
        }
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct ResolvedKey {
    pub id: usize,
    pub app: Option<String>,
    pub label: String,
    pub icon: String,
    pub keys: Option<Vec<String>>,
    pub run: Option<Vec<String>>,
    pub themes: Vec<&'static str>,
}

#[derive(Debug, Clone)]
pub struct LoadedDeck {
    pub payload: Value,
    pub keys: Vec<ResolvedKey>,
    pub rev: String,
}

#[derive(Default)]
struct DeckCache {
    sig: Option<(u128, u64)>,
    loaded: Option<LoadedDeck>,
}

static DECK_CACHE: std::sync::OnceLock<Mutex<DeckCache>> = std::sync::OnceLock::new();

fn cache_mutex() -> &'static Mutex<DeckCache> {
    DECK_CACHE.get_or_init(|| Mutex::new(DeckCache::default()))
}

pub fn data_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(local).join("phone-deck");
        }
        if let Some(home) = std::env::var_os("USERPROFILE") {
            return PathBuf::from(home).join("AppData").join("Local").join("phone-deck");
        }
        return PathBuf::from("phone-deck-data");
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("phone-deck");
        }
        return PathBuf::from("phone-deck-data");
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
            return PathBuf::from(xdg).join("phone-deck");
        }
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join(".local/share/phone-deck");
        }
        PathBuf::from("phone-deck-data")
    }
}

pub fn buttons_path(dir: &Path) -> PathBuf {
    dir.join("buttons.json")
}

pub fn token_path(dir: &Path) -> PathBuf {
    dir.join(".token")
}

pub fn generate_token() -> Result<String, String> {
    let mut bytes = [0u8; 24];
    getrandom::getrandom(&mut bytes).map_err(|e| format!("random failed: {e}"))?;
    use base64::Engine;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes))
}

pub fn load_or_create_token(dir: &Path) -> Result<String, String> {
    fs::create_dir_all(dir).map_err(|e| format!("create data dir {}: {e}", dir.display()))?;
    let path = token_path(dir);
    if path.exists() {
        let tok = fs::read_to_string(&path)
            .map_err(|e| format!("read token {}: {e}", path.display()))?
            .trim()
            .to_string();
        if !tok.is_empty() {
            return Ok(tok);
        }
    }
    let tok = generate_token()?;
    write_secret_file(&path, &tok)?;
    Ok(tok)
}

fn write_secret_file(path: &Path, content: &str) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)
            .map_err(|e| format!("write token {}: {e}", path.display()))?;
        f.write_all(content.as_bytes())
            .map_err(|e| format!("write token {}: {e}", path.display()))?;
        return Ok(());
    }
    #[cfg(not(unix))]
    {
        fs::write(path, content).map_err(|e| format!("write token {}: {e}", path.display()))
    }
}

pub fn tokens_equal(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    ab.len() == bb.len() && bool::from(ab.ct_eq(bb))
}

pub fn default_buttons_json() -> Value {
    let mut pages = Map::new();
    pages.insert(
        "Apps".into(),
        Value::Array(vec![
            serde_json::json!({"label": "Browser", "keys": "ctrl+l"}),
            serde_json::json!({"label": "Terminal", "keys": "ctrl+alt+t"}),
        ]),
    );
    pages.insert("Games".into(), Value::Array(vec![]));
    pages.insert(
        "Actions".into(),
        Value::Array(vec![
            serde_json::json!({"label": "Play / Pause", "keys": "playpause"}),
            serde_json::json!({"label": "Next track", "keys": "nextsong"}),
            serde_json::json!({"label": "Previous", "keys": "previoussong"}),
            serde_json::json!({"label": "Mute", "keys": "mute"}),
            serde_json::json!({"label": "Mute mic", "keys": "micmute"}),
            serde_json::json!({"label": "Copy", "keys": "ctrl+c"}),
        ]),
    );
    let mut root = Map::new();
    root.insert("theme".into(), serde_json::to_value(ThemeConfig::default()).unwrap());
    root.insert("pages".into(), Value::Object(pages));
    root.insert("media".into(), Value::Array(vec![]));
    root.insert("macros".into(), Value::Array(vec![]));
    Value::Object(root)
}

pub fn ensure_default_buttons(dir: &Path) -> Result<PathBuf, String> {
    fs::create_dir_all(dir).map_err(|e| format!("create data dir {}: {e}", dir.display()))?;
    let path = buttons_path(dir);
    if !path.exists() {
        let embedded = include_str!("../Software/PC Deck Server/buttons.json");
        let val: Value = serde_json::from_str(embedded).unwrap_or_else(|_| default_buttons_json());
        // On non-Linux first install, seed clean cross-platform starter pages if Linux-specific desktop ids don't apply
        #[cfg(not(target_os = "linux"))]
        let val = {
            let _ = val;
            default_buttons_json()
        };
        let text = serde_json::to_string_pretty(&val).map_err(|e| e.to_string())?;
        fs::write(&path, text).map_err(|e| format!("write {}: {e}", path.display()))?;
    }
    Ok(path)
}

pub fn file_rev(path: &Path) -> Result<(u128, u64, String), String> {
    let meta = fs::metadata(path).map_err(|e| format!("stat {}: {e}", path.display()))?;
    let ns = meta
        .modified()
        .map_err(|e| e.to_string())?
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let len = meta.len();
    Ok((ns, len, ns.to_string()))
}

pub fn load_deck(dir: &Path) -> Result<LoadedDeck, String> {
    let path = buttons_path(dir);
    let (ns, len, rev) = file_rev(&path)?;
    let sig = (ns, len);
    {
        let guard = cache_mutex().lock().unwrap();
        if guard.sig == Some(sig) {
            if let Some(ref cached) = guard.loaded {
                return Ok(cached.clone());
            }
        }
    }

    let raw = fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let mut root: Value = serde_json::from_str(&raw)
        .map_err(|e| format!("buttons.json invalid JSON: {e}"))?;
    let obj = root
        .as_object_mut()
        .ok_or_else(|| "buttons.json must be a JSON object".to_string())?;

    // Normalize theme with defaults
    let theme: ThemeConfig = obj
        .get("theme")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    obj.insert("theme".into(), serde_json::to_value(&theme).unwrap());

    let app_map: HashMap<String, (String, String)> = platform::list_apps()
        .into_iter()
        .map(|a| (a.id, (a.name, a.icon)))
        .collect();

    let mut keys = Vec::new();
    let mut resolve_item = |item: &mut Value, default_themes: &[&'static str]| -> Result<(), String> {
        let map = item
            .as_object_mut()
            .ok_or_else(|| "button entry must be an object".to_string())?;
        let app = map.get("app").and_then(|v| v.as_str()).map(str::to_string);
        let run = map.get("run").and_then(|v| {
            v.as_array().map(|arr| {
                arr.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect::<Vec<_>>()
            })
        });

        let mut parsed_keys: Option<Vec<String>> = None;
        if let Some(kval) = map.get("keys") {
            let list = match kval {
                Value::String(s) => vec![s.clone()],
                Value::Array(arr) => arr
                    .iter()
                    .map(|x| {
                        x.as_str()
                            .map(str::to_string)
                            .ok_or_else(|| "keys array elements must be strings".to_string())
                    })
                    .collect::<Result<Vec<_>, _>>()?,
                _ => return Err("keys must be string or array".into()),
            };
            for combo in &list {
                platform::validate_key_combo(combo)?;
            }
            map.insert(
                "keys".into(),
                Value::Array(list.iter().cloned().map(Value::String).collect()),
            );
            parsed_keys = Some(list);
        }

        let themes: Vec<&'static str> = if app.is_some() {
            APP_THEMES.to_vec()
        } else {
            default_themes.to_vec()
        };

        if let Some(ref app_id) = app {
            let meta = app_map
                .get(app_id)
                .cloned()
                .or_else(|| platform::resolve_app_meta(app_id));
            let (def_name, def_icon) = meta.unwrap_or_else(|| (app_id.clone(), String::new()));
            if !map.contains_key("label") || map.get("label").and_then(|v| v.as_str()).unwrap_or("").is_empty() {
                map.insert("label".into(), Value::String(def_name));
            }
            if !map.contains_key("icon") || map.get("icon").and_then(|v| v.as_str()).unwrap_or("").is_empty() {
                map.insert("icon".into(), Value::String(def_icon));
            }
        } else if parsed_keys.is_none() && run.is_none() {
            return Err("button needs \"app\", \"keys\", or \"run\"".into());
        }

        let label = map
            .get("label")
            .and_then(|v| v.as_str())
            .unwrap_or("?")
            .to_string();
        let icon = map
            .get("icon")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let id = keys.len();
        map.insert("id".into(), Value::Number(id.into()));

        keys.push(ResolvedKey {
            id,
            app,
            label,
            icon,
            keys: parsed_keys,
            run,
            themes,
        });
        Ok(())
    };

    if let Some(pages) = obj.get_mut("pages").and_then(|v| v.as_object_mut()) {
        for (_name, arr) in pages.iter_mut() {
            if let Some(items) = arr.as_array_mut() {
                for item in items.iter_mut() {
                    resolve_item(item, APP_THEMES)?;
                }
            }
        }
    } else {
        return Err("buttons.json must have a 'pages' object".into());
    }

    for (section, themes) in [("media", &["breeze"][..]), ("macros", &["breeze-dark"][..])] {
        if let Some(items) = obj.get_mut(section).and_then(|v| v.as_array_mut()) {
            for item in items.iter_mut() {
                resolve_item(item, themes)?;
            }
        }
    }

    obj.insert("rev".into(), Value::String(rev.clone()));
    let loaded = LoadedDeck {
        payload: root,
        keys,
        rev,
    };

    let mut guard = cache_mutex().lock().unwrap();
    guard.sig = Some(sig);
    guard.loaded = Some(loaded.clone());
    Ok(loaded)
}

pub fn read_raw_config(dir: &Path) -> Result<Value, String> {
    let path = ensure_default_buttons(dir)?;
    let raw = fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let mut val: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
    if let Some(obj) = val.as_object_mut() {
        let theme: ThemeConfig = obj
            .get("theme")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        obj.entry("theme")
            .or_insert_with(|| serde_json::to_value(theme).unwrap());
    }
    Ok(val)
}

pub fn write_raw_config(dir: &Path, mut data: Value) -> Result<(), String> {
    let obj = data
        .as_object_mut()
        .ok_or_else(|| "config must be an object".to_string())?;
    let pages = obj
        .get("pages")
        .and_then(|v| v.as_object())
        .ok_or_else(|| "config must have a 'pages' object".to_string())?;

    for (page, items_val) in pages {
        let items = items_val
            .as_array()
            .ok_or_else(|| format!("page {page:?} must be a list"))?;
        for item_val in items {
            let item = item_val
                .as_object()
                .ok_or_else(|| "each button must be an object".to_string())?;
            if !item.contains_key("app") && !item.contains_key("keys") && !item.contains_key("run") {
                return Err(format!("every button needs app, keys, or run: {item:?}"));
            }
            if let Some(keys) = item.get("keys") {
                match keys {
                    Value::String(s) => platform::validate_key_combo(s)?,
                    Value::Array(arr) => {
                        for k in arr {
                            let s = k.as_str().ok_or_else(|| "shortcut must be string".to_string())?;
                            platform::validate_key_combo(s)?;
                        }
                    }
                    _ => return Err("keys must be a string or list".into()),
                }
            }
        }
    }

    if let Some(theme_val) = obj.get("theme") {
        let mut t: ThemeConfig =
            serde_json::from_value(theme_val.clone()).map_err(|e| format!("invalid theme: {e}"))?;
        t.cols = t.cols.clamp(3, 7);
        obj.insert("theme".into(), serde_json::to_value(t).unwrap());
    }

    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let path = buttons_path(dir);
    let tmp = dir.join("buttons.json.tmp");
    let text = serde_json::to_string_pretty(&data).map_err(|e| e.to_string())?;
    fs::write(&tmp, text).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, &path).map_err(|e| format!("replace {}: {e}", path.display()))?;

    let mut guard = cache_mutex().lock().unwrap();
    guard.sig = None;
    guard.loaded = None;
    Ok(())
}

pub fn invalidate_cache() {
    let mut guard = cache_mutex().lock().unwrap();
    guard.sig = None;
    guard.loaded = None;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_defaults_and_clamping() {
        let dir = std::env::temp_dir().join(format!("pd-cfg-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let cfg = serde_json::json!({
            "theme": { "preset": "custom", "style": "tactile", "cols": 99 },
            "pages": { "Apps": [{ "label": "Copy", "keys": "ctrl+c" }] }
        });
        write_raw_config(&dir, cfg).unwrap();
        let read = read_raw_config(&dir).unwrap();
        assert_eq!(read["theme"]["cols"], 7);
        assert_eq!(read["theme"]["style"], "tactile");

        let bad = serde_json::json!({
            "pages": { "Apps": [{ "label": "Bad", "keys": "ctrl+not_a_real_key" }] }
        });
        assert!(write_raw_config(&dir, bad).is_err());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn constant_time_token_compare() {
        assert!(tokens_equal("abc123", "abc123"));
        assert!(!tokens_equal("abc123", "abc124"));
        assert!(!tokens_equal("abc123", "abc12"));
    }
}
