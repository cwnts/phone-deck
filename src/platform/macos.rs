use crate::platform::{
    cached_art_fetch, DesktopApp, IconData, SpotifyState, SystemControlState,
};
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

pub fn os_cpu_temp() -> Option<f64> {
    None
}

fn app_search_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![
        PathBuf::from("/Applications"),
        PathBuf::from("/System/Applications"),
        PathBuf::from("/System/Applications/Utilities"),
    ];
    if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join("Applications"));
    }
    dirs
}

fn scan_bundles() -> BTreeMap<String, (String, PathBuf, String)> {
    let mut out = BTreeMap::new();
    for base in app_search_dirs() {
        let Ok(entries) = fs::read_dir(&base) else { continue };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.extension().and_then(|s| s.to_str()) != Some("app") {
                continue;
            }
            let Some(stem) = p.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let plist_path = p.join("Contents/Info.plist");
            let mut name = stem.to_string();
            let mut icon_file = String::new();
            let mut id = stem.to_string();
            if let Ok(plist::Value::Dictionary(dict)) = plist::Value::from_file(&plist_path) {
                if let Some(s) = dict
                    .get("CFBundleDisplayName")
                    .or_else(|| dict.get("CFBundleName"))
                    .and_then(|v| v.as_string())
                {
                    if !s.is_empty() {
                        name = s.to_string();
                    }
                }
                if let Some(s) = dict.get("CFBundleIdentifier").and_then(|v| v.as_string()) {
                    if !s.is_empty() {
                        id = s.to_string();
                    }
                }
                if let Some(s) = dict
                    .get("CFBundleIconFile")
                    .or_else(|| dict.get("CFBundleIconName"))
                    .and_then(|v| v.as_string())
                {
                    icon_file = s.to_string();
                }
            }
            let mut icon_path = String::new();
            if !icon_file.is_empty() {
                let res = p.join("Contents/Resources");
                let cand = if icon_file.ends_with(".icns") {
                    res.join(&icon_file)
                } else {
                    res.join(format!("{icon_file}.icns"))
                };
                if cand.is_file() {
                    icon_path = cand.to_string_lossy().into_owned();
                }
            }
            out.entry(id).or_insert((name, p, icon_path));
        }
    }
    out
}

pub fn os_list_apps() -> Vec<DesktopApp> {
    let mut apps: Vec<DesktopApp> = scan_bundles()
        .into_iter()
        .map(|(id, (name, _, icon))| DesktopApp { id, name, icon })
        .collect();
    apps.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    apps
}

pub fn resolve_app_meta(app_id: &str) -> Option<(String, String)> {
    let map = scan_bundles();
    if let Some((name, _, icon)) = map.get(app_id) {
        return Some((name.clone(), icon.clone()));
    }
    for (_id, (name, path, icon)) in map {
        if name.eq_ignore_ascii_case(app_id)
            || path.file_stem().and_then(|s| s.to_str()) == Some(app_id)
        {
            return Some((name, icon));
        }
    }
    None
}

fn extract_png_from_icns(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 8 || &data[0..4] != b"icns" {
        return None;
    }
    let preferred = [b"ic09", b"ic08", b"ic10", b"ic07", b"icp6", b"icp5"];
    let mut best: Option<(usize, Vec<u8>)> = None;
    let mut pos = 8usize;
    while pos + 8 <= data.len() {
        let typ = &data[pos..pos + 4];
        let len = u32::from_be_bytes([data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]]) as usize;
        if len < 8 || pos + len > data.len() {
            break;
        }
        let payload = &data[pos + 8..pos + len];
        if payload.starts_with(b"\x89PNG\r\n\x1a\n") {
            let prio = preferred.iter().position(|p| *p == typ).unwrap_or(99);
            if best.as_ref().map(|b| prio < b.0).unwrap_or(true) {
                best = Some((prio, payload.to_vec()));
            }
        }
        pos += len;
    }
    best.map(|b| b.1)
}

pub fn os_load_icon(name_or_app: &str, is_app: bool, _themes: &[&str]) -> Option<IconData> {
    let icon_str = if is_app {
        resolve_app_meta(name_or_app).map(|m| m.1)?
    } else {
        name_or_app.to_string()
    };
    let path = Path::new(&icon_str);
    if !path.is_file() {
        return None;
    }
    if path.extension().and_then(|s| s.to_str()) == Some("icns") {
        let bytes = fs::read(path).ok()?;
        if let Some(png) = extract_png_from_icns(&bytes) {
            return Some(IconData {
                bytes: png,
                content_type: "image/png",
            });
        }
        // Fallback: sips conversion to temp PNG
        let tmp = std::env::temp_dir().join(format!(
            "pd-ico-{}.png",
            path.file_stem().and_then(|s| s.to_str()).unwrap_or("app")
        ));
        let ok = Command::new("sips")
            .args(["-s", "format", "png", "-Z", "128"])
            .arg(path)
            .arg("--out")
            .arg(&tmp)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok {
            let png = fs::read(&tmp).ok();
            let _ = fs::remove_file(&tmp);
            if let Some(bytes) = png {
                return Some(IconData {
                    bytes,
                    content_type: "image/png",
                });
            }
        }
        return None;
    }
    let bytes = fs::read(path).ok()?;
    Some(IconData {
        bytes,
        content_type: "image/png",
    })
}

pub fn launch_app(app_id: &str) -> Result<(), String> {
    let map = scan_bundles();
    if let Some((_, path, _)) = map.get(app_id) {
        return Command::new("open")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string());
    }
    Command::new("open")
        .args(["-a", app_id])
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

// ---------- Keyboard (CoreGraphics CGEvent) ----------

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn CGEventCreateKeyboardEvent(source: *const c_void, virtual_key: u16, key_down: bool) -> *mut c_void;
    fn CGEventSetFlags(event: *mut c_void, flags: u64);
    fn CGEventPost(tap: u32, event: *mut c_void);
    fn CFRelease(cf: *const c_void);
}

const K_CG_HID_EVENT_TAP: u32 = 0;
const FLAG_SHIFT: u64 = 0x0002_0000;
const FLAG_CTRL: u64 = 0x0004_0000;
const FLAG_ALT: u64 = 0x0008_0000;
const FLAG_CMD: u64 = 0x0010_0000;

enum MacKey {
    Code(u16),
    Mod(u64),
    Media(&'static str),
}

fn lookup_mac_key(name: &str) -> Option<MacKey> {
    let k = name.trim().to_ascii_lowercase();
    match k.as_str() {
        "ctrl" | "leftctrl" | "rightctrl" => Some(MacKey::Mod(FLAG_CTRL)),
        "shift" | "leftshift" | "rightshift" => Some(MacKey::Mod(FLAG_SHIFT)),
        "alt" | "leftalt" | "rightalt" | "option" => Some(MacKey::Mod(FLAG_ALT)),
        "super" | "meta" | "win" | "cmd" | "leftmeta" | "rightmeta" => Some(MacKey::Mod(FLAG_CMD)),
        "playpause" => Some(MacKey::Media("playpause")),
        "nextsong" => Some(MacKey::Media("next")),
        "previoussong" => Some(MacKey::Media("prev")),
        "volumeup" => Some(MacKey::Media("volup")),
        "volumedown" => Some(MacKey::Media("voldown")),
        "mute" => Some(MacKey::Media("mute")),
        "micmute" => Some(MacKey::Media("micmute")),
        "a" => Some(MacKey::Code(0x00)),
        "s" => Some(MacKey::Code(0x01)),
        "d" => Some(MacKey::Code(0x02)),
        "f" => Some(MacKey::Code(0x03)),
        "h" => Some(MacKey::Code(0x04)),
        "g" => Some(MacKey::Code(0x05)),
        "z" => Some(MacKey::Code(0x06)),
        "x" => Some(MacKey::Code(0x07)),
        "c" => Some(MacKey::Code(0x08)),
        "v" => Some(MacKey::Code(0x09)),
        "b" => Some(MacKey::Code(0x0B)),
        "q" => Some(MacKey::Code(0x0C)),
        "w" => Some(MacKey::Code(0x0D)),
        "e" => Some(MacKey::Code(0x0E)),
        "r" => Some(MacKey::Code(0x0F)),
        "y" => Some(MacKey::Code(0x10)),
        "t" => Some(MacKey::Code(0x11)),
        "1" => Some(MacKey::Code(0x12)),
        "2" => Some(MacKey::Code(0x13)),
        "3" => Some(MacKey::Code(0x14)),
        "4" => Some(MacKey::Code(0x15)),
        "6" => Some(MacKey::Code(0x16)),
        "5" => Some(MacKey::Code(0x17)),
        "9" => Some(MacKey::Code(0x19)),
        "7" => Some(MacKey::Code(0x1A)),
        "8" => Some(MacKey::Code(0x1C)),
        "0" => Some(MacKey::Code(0x1D)),
        "o" => Some(MacKey::Code(0x1F)),
        "u" => Some(MacKey::Code(0x20)),
        "i" => Some(MacKey::Code(0x22)),
        "p" => Some(MacKey::Code(0x23)),
        "enter" | "return" => Some(MacKey::Code(0x24)),
        "l" => Some(MacKey::Code(0x25)),
        "j" => Some(MacKey::Code(0x26)),
        "k" => Some(MacKey::Code(0x28)),
        "n" => Some(MacKey::Code(0x2D)),
        "m" => Some(MacKey::Code(0x2E)),
        "tab" => Some(MacKey::Code(0x30)),
        "space" => Some(MacKey::Code(0x31)),
        "backspace" => Some(MacKey::Code(0x33)),
        "esc" | "escape" => Some(MacKey::Code(0x35)),
        "f1" => Some(MacKey::Code(0x7A)),
        "f2" => Some(MacKey::Code(0x78)),
        "f3" => Some(MacKey::Code(0x63)),
        "f4" => Some(MacKey::Code(0x76)),
        "f5" => Some(MacKey::Code(0x60)),
        "f6" => Some(MacKey::Code(0x61)),
        "f7" => Some(MacKey::Code(0x62)),
        "f8" => Some(MacKey::Code(0x64)),
        "f9" => Some(MacKey::Code(0x65)),
        "f10" => Some(MacKey::Code(0x6D)),
        "f11" => Some(MacKey::Code(0x67)),
        "f12" => Some(MacKey::Code(0x6F)),
        "home" => Some(MacKey::Code(0x73)),
        "pageup" => Some(MacKey::Code(0x74)),
        "delete" | "del" => Some(MacKey::Code(0x75)),
        "end" => Some(MacKey::Code(0x77)),
        "pagedown" => Some(MacKey::Code(0x79)),
        "left" => Some(MacKey::Code(0x7B)),
        "right" => Some(MacKey::Code(0x7C)),
        "down" => Some(MacKey::Code(0x7D)),
        "up" => Some(MacKey::Code(0x7E)),
        _ => None,
    }
}

pub fn validate_key_combo(combo: &str) -> Result<(), String> {
    for part in combo.split('+') {
        if lookup_mac_key(part).is_none() {
            return Err(format!("unknown key \"{part}\" in \"{combo}\""));
        }
    }
    Ok(())
}

pub fn press_keys(combos: &[String]) -> Result<(), String> {
    for combo in combos {
        let mut flags = 0u64;
        let mut codes = Vec::new();
        let mut media: Option<&'static str> = None;
        for part in combo.split('+') {
            match lookup_mac_key(part).ok_or_else(|| format!("unknown key {part}"))? {
                MacKey::Mod(f) => flags |= f,
                MacKey::Code(c) => codes.push(c),
                MacKey::Media(m) => media = Some(m),
            }
        }
        if let Some(m) = media {
            match m {
                "playpause" | "next" | "prev" => {
                    let _ = run_osascript(match m {
                        "playpause" => "if application \"Spotify\" is running then tell application \"Spotify\" to playpause",
                        "next" => "if application \"Spotify\" is running then tell application \"Spotify\" to next track",
                        _ => "if application \"Spotify\" is running then tell application \"Spotify\" to previous track",
                    });
                }
                "volup" => { let _ = run_osascript("set volume output volume ((output volume of (get volume settings)) + 6)"); }
                "voldown" => { let _ = run_osascript("set volume output volume ((output volume of (get volume settings)) - 6)"); }
                "mute" => { let _ = set_control("sound", None); }
                "micmute" => { let _ = set_control("mic", None); }
                _ => {}
            }
            continue;
        }
        unsafe {
            for &code in &codes {
                let ev = CGEventCreateKeyboardEvent(std::ptr::null(), code, true);
                if !ev.is_null() {
                    CGEventSetFlags(ev, flags);
                    CGEventPost(K_CG_HID_EVENT_TAP, ev);
                    CFRelease(ev);
                }
            }
            std::thread::sleep(Duration::from_millis(25));
            for &code in codes.iter().rev() {
                let ev = CGEventCreateKeyboardEvent(std::ptr::null(), code, false);
                if !ev.is_null() {
                    CGEventSetFlags(ev, flags);
                    CGEventPost(K_CG_HID_EVENT_TAP, ev);
                    CFRelease(ev);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    Ok(())
}

// ---------- Audio & Brightness ----------

fn run_osascript(script: &str) -> String {
    Command::new("osascript")
        .args(["-e", script])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

pub fn system_state() -> SystemControlState {
    let out = run_osascript("get volume settings");
    let mut vol = 0u8;
    let mut sound_muted = false;
    let mut mic_muted = false;
    for part in out.split(',') {
        let p = part.trim();
        if let Some(v) = p.strip_prefix("output volume:") {
            vol = v.trim().parse::<u8>().unwrap_or(0).min(100);
        } else if let Some(v) = p.strip_prefix("output muted:") {
            sound_muted = v.trim() == "true";
        } else if let Some(v) = p.strip_prefix("input volume:") {
            mic_muted = v.trim().parse::<u8>().unwrap_or(100) == 0;
        }
    }
    SystemControlState {
        volume: vol,
        sound_muted,
        mic_muted,
        brightness: None,
    }
}

pub fn set_control(what: &str, value: Option<i64>) -> Result<(), String> {
    match what {
        "volume" => {
            let v = value.unwrap_or(0).clamp(0, 100);
            run_osascript(&format!("set volume output volume {v}"));
            Ok(())
        }
        "brightness" => Ok(()),
        "sound" => {
            run_osascript("set volume output muted (not (output muted of (get volume settings)))");
            Ok(())
        }
        "mic" => {
            run_osascript("if (input volume of (get volume settings)) = 0 then set volume input volume 100 else set volume input volume 0");
            Ok(())
        }
        other => Err(format!("unknown control {other:?}")),
    }
}

// ---------- Media (Spotify AppleScript) ----------

pub async fn media_state() -> SpotifyState {
    tokio::task::spawn_blocking(query_spotify_apple).await.unwrap_or_default()
}

fn query_spotify_apple() -> SpotifyState {
    let script = r#"
if application "Spotify" is running then
  tell application "Spotify"
    set st to player state as string
    set tr to name of current track
    set ar to artist of current track
    set du to duration of current track
    set po to player position
    set au to artwork url of current track
    return st & "|||" & tr & "|||" & ar & "|||" & (du as string) & "|||" & (po as string) & "|||" & au
  end tell
end if
"#;
    let out = run_osascript(script);
    if out.is_empty() {
        return SpotifyState::default();
    }
    let parts: Vec<&str> = out.split("|||").collect();
    if parts.len() < 6 {
        return SpotifyState::default();
    }
    let playing = parts[0].trim() == "playing";
    let length_ms = parts[3].trim().parse::<f64>().unwrap_or(0.0);
    let pos_s = parts[4].trim().parse::<f64>().unwrap_or(0.0);
    SpotifyState {
        running: true,
        playing,
        title: parts[1].to_string(),
        artist: parts[2].to_string(),
        length: (length_ms * 1000.0).max(0.0) as u64,
        position: (pos_s * 1_000_000.0).max(0.0) as u64,
        art: !parts[5].trim().is_empty(),
    }
}

pub async fn media_art() -> Option<(Vec<u8>, &'static str)> {
    let url = tokio::task::spawn_blocking(|| {
        run_osascript(
            "if application \"Spotify\" is running then tell application \"Spotify\" to artwork url of current track",
        )
    })
    .await
    .ok()?;
    if url.is_empty() {
        return None;
    }
    tokio::task::spawn_blocking(move || cached_art_fetch(&url))
        .await
        .ok()
        .flatten()
}

pub async fn media_action(action: &str) -> Result<(), String> {
    let cmd = match action {
        "playpause" => "playpause",
        "next" => "next track",
        "prev" => "previous track",
        other => return Err(format!("unknown action {other:?}")),
    };
    let script = format!("if application \"Spotify\" is running then tell application \"Spotify\" to {cmd}");
    tokio::task::spawn_blocking(move || {
        run_osascript(&script);
    })
    .await
    .ok();
    Ok(())
}

// ---------- Service & App Bundle ----------

const PLIST_NAME: &str = "com.phonedeck.server.plist";

pub fn service_active() -> bool {
    let addr: std::net::SocketAddr = ([127, 0, 0, 1], crate::config::DECK_PORT).into();
    std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(250)).is_ok()
}

fn plist_path() -> Result<PathBuf, String> {
    let home = std::env::var_os("HOME").ok_or("HOME missing")?;
    Ok(PathBuf::from(home).join("Library/LaunchAgents").join(PLIST_NAME))
}

pub fn restart_service() -> Result<(), String> {
    let plist = plist_path()?;
    let _ = Command::new("launchctl").args(["unload"]).arg(&plist).status();
    let st = Command::new("launchctl").args(["load", "-w"]).arg(&plist).status().map_err(|e| e.to_string())?;
    if st.success() {
        Ok(())
    } else {
        Err("launchctl reload failed".into())
    }
}

pub fn install_service(exe_path: &Path) -> Result<String, String> {
    let plist = plist_path()?;
    if let Some(parent) = plist.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let body = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n  <key>Label</key><string>com.phonedeck.server</string>\n  <key>ProgramArguments</key>\n  <array>\n    <string>{}</string>\n    <string>serve</string>\n  </array>\n  <key>RunAtLoad</key><true/>\n  <key>KeepAlive</key><true/>\n</dict>\n</plist>\n",
        exe_path.display()
    );
    fs::write(&plist, body).map_err(|e| e.to_string())?;
    let _ = Command::new("launchctl").args(["unload"]).arg(&plist).status();
    let _ = Command::new("launchctl").args(["load", "-w"]).arg(&plist).status();
    Ok(format!("LaunchAgent installed at {}", plist.display()))
}

pub fn install_desktop_config_app(exe_path: &Path, _data_dir: &Path) -> Result<String, String> {
    let home = std::env::var_os("HOME").ok_or("HOME missing")?;
    let app_dir = PathBuf::from(home).join("Applications/Phone Deck Config.app/Contents");
    let macos_dir = app_dir.join("MacOS");
    let res_dir = app_dir.join("Resources");
    fs::create_dir_all(&macos_dir).map_err(|e| e.to_string())?;
    fs::create_dir_all(&res_dir).map_err(|e| e.to_string())?;

    let info = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n  <key>CFBundleName</key><string>Phone Deck Config</string>\n  <key>CFBundleIdentifier</key><string>com.phonedeck.config</string>\n  <key>CFBundleExecutable</key><string>phone-deck-config</string>\n  <key>CFBundlePackageType</key><string>APPL</string>\n  <key>LSUIElement</key><true/>\n</dict>\n</plist>\n";
    fs::write(app_dir.join("Info.plist"), info).map_err(|e| e.to_string())?;

    let script_path = macos_dir.join("phone-deck-config");
    let script = format!("#!/bin/sh\nexec \"{}\" config\n", exe_path.display());
    fs::write(&script_path, script).map_err(|e| e.to_string())?;
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&script_path, fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;

    Ok(format!("App bundle installed at ~/Applications/Phone Deck Config.app"))
}

pub fn uninstall_pc() -> Result<Vec<String>, String> {
    let mut removed = Vec::new();
    if let Ok(plist) = plist_path() {
        let _ = Command::new("launchctl").args(["unload", "-w"]).arg(&plist).status();
        if plist.exists() && fs::remove_file(&plist).is_ok() {
            removed.push(plist.display().to_string());
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let app = PathBuf::from(home).join("Applications/Phone Deck Config.app");
        if app.exists() && fs::remove_dir_all(&app).is_ok() {
            removed.push(app.display().to_string());
        }
    }
    Ok(removed)
}
