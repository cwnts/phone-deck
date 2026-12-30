use crate::platform::{
    cached_art_fetch, which_in_path, DesktopApp, IconData, SpotifyState, SystemControlState,
};
use evdev::{uinput::VirtualDevice, uinput::VirtualDeviceBuilder, AttributeSet, EventType, InputEvent, Key};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

fn xdg_data_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(xdg));
    } else if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share"));
    }
    let sys_dirs = std::env::var("XDG_DATA_DIRS")
        .unwrap_or_else(|_| "/usr/local/share:/usr/share".to_string());
    for d in sys_dirs.split(':').filter(|s| !s.is_empty()) {
        dirs.push(PathBuf::from(d));
    }
    dirs
}

pub fn os_cpu_temp() -> Option<f64> {
    let entries = fs::read_dir("/sys/class/hwmon").ok()?;
    for entry in entries.flatten() {
        let dir = entry.path();
        let name = fs::read_to_string(dir.join("name")).ok()?;
        let n = name.trim();
        if n == "k10temp" || n == "coretemp" {
            if let Ok(raw) = fs::read_to_string(dir.join("temp1_input")) {
                if let Ok(milli) = raw.trim().parse::<f64>() {
                    return Some(milli / 1000.0);
                }
            }
        }
    }
    None
}

// ---------- Apps & Icons ----------

fn parse_desktop_file(path: &Path) -> Option<(String, String, bool, String, String)> {
    let text = fs::read_to_string(path).ok()?;
    let mut in_entry = false;
    let mut typ = "Application".to_string();
    let mut name = String::new();
    let mut icon = String::new();
    let mut exec = String::new();
    let mut hidden = false;

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let k = k.trim();
            let v = v.trim();
            match k {
                "Type" => typ = v.to_string(),
                "Name" if name.is_empty() => name = v.to_string(),
                "Icon" if icon.is_empty() => icon = v.to_string(),
                "Exec" if exec.is_empty() => exec = v.to_string(),
                "NoDisplay" | "Hidden" if v.eq_ignore_ascii_case("true") => hidden = true,
                _ => {}
            }
        }
    }
    Some((typ, name, hidden, icon, exec))
}

pub fn os_list_apps() -> Vec<DesktopApp> {
    let mut seen: BTreeMap<String, DesktopApp> = BTreeMap::new();
    for base in xdg_data_dirs() {
        let app_dir = base.join("applications");
        let Ok(entries) = fs::read_dir(&app_dir) else { continue };
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("desktop"))
            .collect();
        files.sort();
        for path in files {
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()).map(str::to_string) else {
                continue;
            };
            if seen.contains_key(&stem) {
                continue;
            }
            let Some((typ, name, hidden, icon, _exec)) = parse_desktop_file(&path) else {
                continue;
            };
            if typ != "Application" || hidden {
                continue;
            }
            seen.insert(
                stem.clone(),
                DesktopApp {
                    id: stem.clone(),
                    name: if name.is_empty() { stem } else { name },
                    icon,
                },
            );
        }
    }
    let mut apps: Vec<DesktopApp> = seen.into_values().collect();
    apps.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    apps
}

pub fn resolve_app_meta(app_id: &str) -> Option<(String, String)> {
    for base in xdg_data_dirs() {
        let p = base.join("applications").join(format!("{app_id}.desktop"));
        if p.is_file() {
            if let Some((_, name, _, icon, _)) = parse_desktop_file(&p) {
                return Some((
                    if name.is_empty() {
                        app_id.to_string()
                    } else {
                        name
                    },
                    icon,
                ));
            }
        }
    }
    None
}

fn find_icon_in_theme(name: &str, themes: &[&str]) -> Option<PathBuf> {
    if name.starts_with('/') {
        let p = PathBuf::from(name);
        return if p.is_file() { Some(p) } else { None };
    }
    let dirs = xdg_data_dirs();
    let svg_name = format!("{name}.svg");
    let png_name = format!("{name}.png");
    let jpg_name = format!("{name}.jpg");

    let score = |p: &Path| -> (u8, u32) {
        let is_svg = p.extension().and_then(|s| s.to_str()) == Some("svg");
        let s = p.to_string_lossy();
        let max_dim = s
            .split('/')
            .filter_map(|seg| seg.split('x').next()?.parse::<u32>().ok())
            .max()
            .unwrap_or(512);
        (u8::from(is_svg), max_dim)
    };

    for theme in themes {
        let mut candidates = Vec::new();
        for base in &dirs {
            let tdir = base.join("icons").join(theme);
            let Ok(lvl1) = fs::read_dir(&tdir) else { continue };
            for e1 in lvl1.flatten() {
                let p1 = e1.path();
                if !p1.is_dir() {
                    continue;
                }
                let Ok(lvl2) = fs::read_dir(&p1) else { continue };
                for e2 in lvl2.flatten() {
                    let p2 = e2.path();
                    if !p2.is_dir() {
                        continue;
                    }
                    for fname in [&svg_name, &png_name, &jpg_name] {
                        let cand = p2.join(fname);
                        if cand.is_file() {
                            candidates.push(cand);
                        }
                    }
                }
            }
        }
        if let Some(best) = candidates.into_iter().max_by_key(|p| score(p)) {
            return Some(best);
        }
    }

    for fname in [&svg_name, &png_name, &jpg_name] {
        let cand = Path::new("/usr/share/pixmaps").join(fname);
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

pub fn os_load_icon(name_or_app: &str, is_app: bool, themes: &[&str]) -> Option<IconData> {
    let icon_name = if is_app {
        resolve_app_meta(name_or_app).map(|m| m.1)?
    } else {
        name_or_app.to_string()
    };
    if icon_name.is_empty() {
        return None;
    }
    let path = find_icon_in_theme(&icon_name, themes)?;
    let bytes = fs::read(&path).ok()?;
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let content_type = match ext.as_str() {
        "svg" => "image/svg+xml",
        "jpg" | "jpeg" => "image/jpeg",
        _ => "image/png",
    };
    Some(IconData {
        bytes,
        content_type,
    })
}

pub fn launch_app(app_id: &str) -> Result<(), String> {
    let meta = resolve_app_meta(app_id);
    if meta.is_none() {
        return Err(format!("{app_id} isn't installed on the PC anymore"));
    }
    if which_in_path("kstart").is_some() {
        return Command::new("kstart")
            .args(["--application", app_id])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string());
    }
    if which_in_path("gtk-launch").is_some() {
        return Command::new("gtk-launch")
            .arg(app_id)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string());
    }
    for base in xdg_data_dirs() {
        let p = base.join("applications").join(format!("{app_id}.desktop"));
        if p.is_file() {
            if let Some((_, _, _, _, exec)) = parse_desktop_file(&p) {
                let parts: Vec<String> = exec
                    .split_whitespace()
                    .filter(|t| !t.starts_with('%'))
                    .map(|t| t.trim_matches('"').to_string())
                    .collect();
                if let Some((prog, rest)) = parts.split_first() {
                    return Command::new(prog)
                        .args(rest)
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn()
                        .map(|_| ())
                        .map_err(|e| e.to_string());
                }
            }
        }
    }
    Err(format!("no launcher found for {app_id}"))
}

// ---------- Keyboard (uinput via evdev) ----------

fn lookup_key(name: &str) -> Option<Key> {
    let lower = name.trim().to_ascii_lowercase();
    let mapped = match lower.as_str() {
        "ctrl" | "leftctrl" => "KEY_LEFTCTRL",
        "rightctrl" => "KEY_RIGHTCTRL",
        "shift" | "leftshift" => "KEY_LEFTSHIFT",
        "rightshift" => "KEY_RIGHTSHIFT",
        "alt" | "leftalt" => "KEY_LEFTALT",
        "rightalt" => "KEY_RIGHTALT",
        "super" | "meta" | "win" | "leftmeta" => "KEY_LEFTMETA",
        "rightmeta" => "KEY_RIGHTMETA",
        "esc" | "escape" => "KEY_ESC",
        "enter" | "return" => "KEY_ENTER",
        "tab" => "KEY_TAB",
        "space" => "KEY_SPACE",
        "backspace" => "KEY_BACKSPACE",
        "delete" | "del" => "KEY_DELETE",
        "insert" => "KEY_INSERT",
        "home" => "KEY_HOME",
        "end" => "KEY_END",
        "pageup" => "KEY_PAGEUP",
        "pagedown" => "KEY_PAGEDOWN",
        "up" => "KEY_UP",
        "down" => "KEY_DOWN",
        "left" => "KEY_LEFT",
        "right" => "KEY_RIGHT",
        "playpause" => "KEY_PLAYPAUSE",
        "nextsong" => "KEY_NEXTSONG",
        "previoussong" => "KEY_PREVIOUSSONG",
        "volumeup" => "KEY_VOLUMEUP",
        "volumedown" => "KEY_VOLUMEDOWN",
        "mute" => "KEY_MUTE",
        "micmute" => "KEY_MICMUTE",
        _ => "",
    };
    let candidate = if mapped.is_empty() {
        format!("KEY_{}", lower.to_ascii_uppercase())
    } else {
        mapped.to_string()
    };
    key_name_map().get(candidate.as_str()).copied()
}

fn key_name_map() -> &'static HashMap<&'static str, Key> {
    static MAP: OnceLock<HashMap<&'static str, Key>> = OnceLock::new();
    MAP.get_or_init(|| {
        let mut m = HashMap::new();
        for code in 1..256u16 {
            let k = Key::new(code);
            let dbg = format!("{k:?}");
            if dbg.starts_with("KEY_") {
                let leaked: &'static str = Box::leak(dbg.into_boxed_str());
                m.insert(leaked, k);
            }
        }
        m
    })
}

pub fn validate_key_combo(combo: &str) -> Result<(), String> {
    for part in combo.split('+') {
        if lookup_key(part).is_none() {
            return Err(format!("unknown key \"{part}\" in \"{combo}\""));
        }
    }
    Ok(())
}

static UINPUT_DEV: OnceLock<Mutex<Option<VirtualDevice>>> = OnceLock::new();

pub fn warm_keyboard() {
    let mtx = UINPUT_DEV.get_or_init(|| Mutex::new(None));
    let mut g = mtx.lock().unwrap();
    if g.is_none() {
        *g = build_uinput().ok();
    }
}

fn build_uinput() -> Result<VirtualDevice, String> {
    let mut keys = AttributeSet::<Key>::new();
    for code in 1..256u16 {
        let k = Key::new(code);
        if format!("{k:?}").starts_with("KEY_") {
            keys.insert(k);
        }
    }
    VirtualDeviceBuilder::new()
        .map_err(|e| format!("uinput unavailable (/dev/uinput): {e}"))?
        .name("Phone deck")
        .with_keys(&keys)
        .map_err(|e| format!("uinput keys: {e}"))?
        .build()
        .map_err(|e| format!("uinput build: {e}"))
}

pub fn press_keys(combos: &[String]) -> Result<(), String> {
    let mut parsed = Vec::with_capacity(combos.len());
    for combo in combos {
        let mut codes = Vec::new();
        for part in combo.split('+') {
            codes.push(lookup_key(part).ok_or_else(|| format!("unknown key {part}"))?);
        }
        parsed.push(codes);
    }

    let mtx = UINPUT_DEV.get_or_init(|| Mutex::new(None));
    let mut g = mtx.lock().unwrap();
    if g.is_none() {
        *g = Some(build_uinput()?);
    }
    let dev = g.as_mut().unwrap();
    for codes in parsed {
        let down: Vec<InputEvent> = codes
            .iter()
            .map(|&k| InputEvent::new(EventType::KEY, k.code(), 1))
            .collect();
        dev.emit(&down).map_err(|e| e.to_string())?;
        std::thread::sleep(Duration::from_millis(30));
        let up: Vec<InputEvent> = codes
            .iter()
            .rev()
            .map(|&k| InputEvent::new(EventType::KEY, k.code(), 0))
            .collect();
        dev.emit(&up).map_err(|e| e.to_string())?;
        std::thread::sleep(Duration::from_millis(30));
    }
    Ok(())
}

// ---------- Volume, Mic, Brightness ----------

fn run_output(prog: &str, args: &[&str]) -> String {
    Command::new(prog)
        .args(args)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

fn parse_wpctl_volume(out: &str) -> (u8, bool) {
    let muted = out.contains("MUTED");
    let vol = out
        .split_whitespace()
        .find_map(|tok| tok.parse::<f64>().ok())
        .map(|v| (v * 100.0).round().clamp(0.0, 100.0) as u8)
        .unwrap_or(0);
    (vol, muted)
}

#[derive(Default)]
struct BrightState {
    value: Option<u8>,
    at: Option<Instant>,
    refreshing: bool,
    target: Option<u8>,
    writing: bool,
}

static BRIGHT: OnceLock<Mutex<BrightState>> = OnceLock::new();

fn bright_mtx() -> &'static Mutex<BrightState> {
    BRIGHT.get_or_init(|| Mutex::new(BrightState::default()))
}

fn sysfs_backlight_get() -> Option<u8> {
    let entries = fs::read_dir("/sys/class/backlight").ok()?;
    for e in entries.flatten() {
        let p = e.path();
        let cur = fs::read_to_string(p.join("brightness"))
            .ok()?
            .trim()
            .parse::<f64>()
            .ok()?;
        let max = fs::read_to_string(p.join("max_brightness"))
            .ok()?
            .trim()
            .parse::<f64>()
            .ok()?;
        if max > 0.0 {
            return Some(((cur / max) * 100.0).round().clamp(0.0, 100.0) as u8);
        }
    }
    None
}

fn sysfs_backlight_set(pct: u8) -> bool {
    let Ok(entries) = fs::read_dir("/sys/class/backlight") else {
        return false;
    };
    for e in entries.flatten() {
        let p = e.path();
        if let Ok(max_s) = fs::read_to_string(p.join("max_brightness")) {
            if let Ok(max) = max_s.trim().parse::<f64>() {
                let val = ((f64::from(pct) / 100.0) * max).round() as u64;
                if fs::write(p.join("brightness"), val.to_string()).is_ok() {
                    return true;
                }
            }
        }
    }
    false
}

fn refresh_brightness_bg() {
    let out = run_output("ddcutil", &["getvcp", "10"]);
    let parsed = out
        .split("current value =")
        .nth(1)
        .and_then(|s| s.split(|c: char| !c.is_ascii_digit()).find(|w| !w.is_empty()))
        .and_then(|n| n.parse::<u16>().ok())
        .map(|v| v.min(100) as u8)
        .or_else(sysfs_backlight_get);
    let mut g = bright_mtx().lock().unwrap();
    if g.target.is_none() && !g.writing {
        g.value = parsed;
    }
    g.at = Some(Instant::now());
    g.refreshing = false;
}

fn brightness_get() -> Option<u8> {
    let mut g = bright_mtx().lock().unwrap();
    let stale = g.at.map(|t| t.elapsed() >= Duration::from_secs(30)).unwrap_or(true);
    if !g.refreshing && !g.writing && stale {
        g.refreshing = true;
        std::thread::spawn(refresh_brightness_bg);
    }
    g.value
}

fn brightness_set(value: u8) {
    let value = value.min(100);
    let mut g = bright_mtx().lock().unwrap();
    g.value = Some(value);
    g.at = Some(Instant::now());
    g.target = Some(value);
    if !g.writing {
        g.writing = true;
        std::thread::spawn(|| loop {
            let next = {
                let mut g = bright_mtx().lock().unwrap();
                match g.target.take() {
                    Some(v) => v,
                    None => {
                        g.writing = false;
                        return;
                    }
                }
            };
            if !sysfs_backlight_set(next) {
                let v = next.to_string();
                let _ = Command::new("ddcutil").args(["setvcp", "10", &v]).output();
            }
        });
    }
}

pub fn system_state() -> SystemControlState {
    let (volume, sound_muted) = parse_wpctl_volume(&run_output("wpctl", &["get-volume", "@DEFAULT_AUDIO_SINK@"]));
    let (_, mic_muted) = parse_wpctl_volume(&run_output("wpctl", &["get-volume", "@DEFAULT_AUDIO_SOURCE@"]));
    SystemControlState {
        volume,
        sound_muted,
        mic_muted,
        brightness: brightness_get(),
    }
}

pub fn set_control(what: &str, value: Option<i64>) -> Result<(), String> {
    match what {
        "volume" => {
            let v = value.unwrap_or(0).clamp(0, 100);
            run_output("wpctl", &["set-volume", "@DEFAULT_AUDIO_SINK@", &format!("{v}%")]);
            Ok(())
        }
        "brightness" => {
            brightness_set(value.unwrap_or(0).clamp(0, 100) as u8);
            Ok(())
        }
        "sound" => {
            run_output("wpctl", &["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"]);
            Ok(())
        }
        "mic" => {
            run_output("wpctl", &["set-mute", "@DEFAULT_AUDIO_SOURCE@", "toggle"]);
            Ok(())
        }
        other => Err(format!("unknown control {other:?}")),
    }
}

// ---------- Media (MPRIS over zbus) ----------

static DBUS_CONN: tokio::sync::OnceCell<zbus::Connection> = tokio::sync::OnceCell::const_new();
const SPOTIFY_BUS: &str = "org.mpris.MediaPlayer2.spotify";
const MPRIS_PATH: &str = "/org/mpris/MediaPlayer2";
const PLAYER_IFACE: &str = "org.mpris.MediaPlayer2.Player";

async fn dbus_session() -> Option<&'static zbus::Connection> {
    DBUS_CONN
        .get_or_try_init(|| async { zbus::Connection::session().await })
        .await
        .ok()
}

async fn active_mpris_bus(conn: &zbus::Connection) -> Option<String> {
    let dbus_proxy = zbus::Proxy::new(conn, "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus")
        .await
        .ok()?;
    let names: Vec<String> = dbus_proxy.call("ListNames", &()).await.ok()?;
    if names.iter().any(|n| n == SPOTIFY_BUS) {
        return Some(SPOTIFY_BUS.to_string());
    }
    names
        .into_iter()
        .find(|n| n.starts_with("org.mpris.MediaPlayer2."))
}

pub async fn media_state() -> SpotifyState {
    let Some(conn) = dbus_session().await else {
        return SpotifyState::default();
    };
    let Some(bus_name) = active_mpris_bus(conn).await else {
        return SpotifyState::default();
    };
    let Ok(props) = zbus::Proxy::new(conn, bus_name.as_str(), MPRIS_PATH, "org.freedesktop.DBus.Properties").await else {
        return SpotifyState::default();
    };
    let Ok(status_val) = props.call::<_, _, zbus::zvariant::OwnedValue>("Get", &(PLAYER_IFACE, "PlaybackStatus")).await else {
        return SpotifyState::default();
    };
    let status = String::try_from(status_val).unwrap_or_default();
    let Ok(meta_val) = props.call::<_, _, zbus::zvariant::OwnedValue>("Get", &(PLAYER_IFACE, "Metadata")).await else {
        return SpotifyState::default();
    };
    let meta: HashMap<String, zbus::zvariant::OwnedValue> =
        HashMap::try_from(meta_val).unwrap_or_default();
    let pos_val = props
        .call::<_, _, zbus::zvariant::OwnedValue>("Get", &(PLAYER_IFACE, "Position"))
        .await
        .ok();
    let position = pos_val
        .and_then(|v| i64::try_from(v).ok())
        .unwrap_or(0)
        .max(0) as u64;

    let title = meta
        .get("xesam:title")
        .and_then(|v| String::try_from(v.clone()).ok())
        .unwrap_or_default();
    let artist = meta
        .get("xesam:artist")
        .and_then(|v| Vec::<String>::try_from(v.clone()).ok())
        .map(|a| a.join(", "))
        .unwrap_or_default();
    let length = meta
        .get("mpris:length")
        .and_then(|v| {
            u64::try_from(v.clone())
                .ok()
                .or_else(|| i64::try_from(v.clone()).ok().map(|x| x.max(0) as u64))
        })
        .unwrap_or(0);
    let art = meta
        .get("mpris:artUrl")
        .and_then(|v| String::try_from(v.clone()).ok())
        .map(|s| !s.is_empty())
        .unwrap_or(false);

    SpotifyState {
        running: true,
        playing: status == "Playing",
        title,
        artist,
        length,
        position,
        art,
    }
}

pub async fn media_art() -> Option<(Vec<u8>, &'static str)> {
    let conn = dbus_session().await?;
    let bus_name = active_mpris_bus(conn).await?;
    let props = zbus::Proxy::new(conn, bus_name.as_str(), MPRIS_PATH, "org.freedesktop.DBus.Properties")
        .await
        .ok()?;
    let meta_val: zbus::zvariant::OwnedValue = props
        .call("Get", &(PLAYER_IFACE, "Metadata"))
        .await
        .ok()?;
    let meta: HashMap<String, zbus::zvariant::OwnedValue> = HashMap::try_from(meta_val).ok()?;
    let url = String::try_from(meta.get("mpris:artUrl")?.clone()).ok()?;
    if url.is_empty() {
        return None;
    }
    tokio::task::spawn_blocking(move || cached_art_fetch(&url))
        .await
        .ok()
        .flatten()
}

pub async fn media_action(action: &str) -> Result<(), String> {
    let method = match action {
        "playpause" => "PlayPause",
        "next" => "Next",
        "prev" => "Previous",
        other => return Err(format!("unknown action {other:?}")),
    };
    let Some(conn) = dbus_session().await else {
        return Ok(());
    };
    let Some(bus_name) = active_mpris_bus(conn).await else {
        return Ok(());
    };
    if let Ok(player) = zbus::Proxy::new(conn, bus_name.as_str(), MPRIS_PATH, PLAYER_IFACE).await {
        let _: Result<(), _> = player.call(method, &()).await;
    }
    Ok(())
}

// ---------- Service & Desktop integration ----------

const SERVICE_NAME: &str = "phone-deck.service";

pub fn service_active() -> bool {
    Command::new("systemctl")
        .args(["--user", "is-active", SERVICE_NAME])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "active")
        .unwrap_or(false)
}

pub fn restart_service() -> Result<(), String> {
    let status = Command::new("systemctl")
        .args(["--user", "restart", SERVICE_NAME])
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err("systemctl --user restart phone-deck.service failed".into())
    }
}

pub fn install_service(exe_path: &Path) -> Result<String, String> {
    let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
    let unit_dir = PathBuf::from(home).join(".config/systemd/user");
    fs::create_dir_all(&unit_dir).map_err(|e| e.to_string())?;
    let unit_path = unit_dir.join(SERVICE_NAME);
    let unit = format!(
        "[Unit]\nDescription=Phone Deck Server\nAfter=graphical-session.target\nPartOf=graphical-session.target\n\n[Service]\nExecStart=\"{}\" serve\nRestart=on-failure\nRestartSec=3\n\n[Install]\nWantedBy=graphical-session.target\n",
        exe_path.display()
    );
    fs::write(&unit_path, unit).map_err(|e| format!("write {}: {e}", unit_path.display()))?;
    let _ = Command::new("systemctl").args(["--user", "daemon-reload"]).status();
    let _ = Command::new("systemctl")
        .args(["--user", "enable", SERVICE_NAME])
        .status();
    let st = Command::new("systemctl")
        .args(["--user", "restart", SERVICE_NAME])
        .status()
        .map_err(|e| e.to_string())?;
    if !st.success() {
        return Err("systemctl --user restart phone-deck.service failed".into());
    }
    Ok(format!("systemd user unit installed & started at {}", unit_path.display()))
}

pub fn install_desktop_config_app(exe_path: &Path, _data_dir: &Path) -> Result<String, String> {
    let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
    let base = PathBuf::from(home).join(".local/share");
    let icon_dir = base.join("icons/hicolor/scalable/apps");
    let app_dir = base.join("applications");
    fs::create_dir_all(&icon_dir).map_err(|e| e.to_string())?;
    fs::create_dir_all(&app_dir).map_err(|e| e.to_string())?;

    let icon_path = icon_dir.join("phone-deck-config.svg");
    fs::write(
        &icon_path,
        include_bytes!("../../Software/PC Deck Server/phone-deck-config.svg"),
    )
    .map_err(|e| e.to_string())?;

    let desktop_path = app_dir.join("phone-deck-config.desktop");
    let desktop = format!(
        "[Desktop Entry]\nType=Application\nName=Phone Deck Config\nComment=Configure the phone deck: apps, games, themes, and settings\nExec=\"{}\" config\nIcon=phone-deck-config\nTerminal=false\nCategories=Utility;\nStartupWMClass=phone-deck-config\n",
        exe_path.display()
    );
    fs::write(&desktop_path, desktop).map_err(|e| e.to_string())?;
    let _ = Command::new("update-desktop-database").arg(&app_dir).status();
    Ok(format!("Desktop app installed at {}", desktop_path.display()))
}

pub fn uninstall_pc() -> Result<Vec<String>, String> {
    let mut removed = Vec::new();
    let _ = Command::new("systemctl")
        .args(["--user", "disable", "--now", SERVICE_NAME])
        .status();
    if let Some(home) = std::env::var_os("HOME") {
        let h = PathBuf::from(home);
        for p in [
            h.join(".config/systemd/user").join(SERVICE_NAME),
            h.join(".local/share/applications/phone-deck-config.desktop"),
            h.join(".local/share/icons/hicolor/scalable/apps/phone-deck-config.svg"),
        ] {
            if p.exists() && fs::remove_file(&p).is_ok() {
                removed.push(p.display().to_string());
            }
        }
    }
    let _ = Command::new("systemctl").args(["--user", "daemon-reload"]).status();
    Ok(removed)
}
