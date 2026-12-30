use serde::Serialize;
use std::collections::HashMap;
use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use sysinfo::{Components, CpuRefreshKind, MemoryRefreshKind, Networks, RefreshKind, System};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

#[derive(Debug, Clone, Serialize)]
pub struct DesktopApp {
    pub id: String,
    pub name: String,
    pub icon: String,
}

#[derive(Debug, Clone)]
pub struct IconData {
    pub bytes: Vec<u8>,
    pub content_type: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub struct CpuStats {
    pub load: f64,
    pub temp: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct GpuStats {
    pub load: f64,
    pub temp: Option<f64>,
    pub used: f64,
    pub total: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct MemStats {
    pub used: f64,
    pub total: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct NetStats {
    pub down: f64,
    pub up: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SystemStatsPayload {
    pub cpu: CpuStats,
    pub gpu: Option<GpuStats>,
    pub mem: MemStats,
    pub net: NetStats,
    pub mic_muted: bool,
    pub sound_muted: bool,
    pub rev: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SystemControlState {
    pub volume: u8,
    pub sound_muted: bool,
    pub mic_muted: bool,
    pub brightness: Option<u8>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SpotifyState {
    pub running: bool,
    pub playing: bool,
    pub title: String,
    pub artist: String,
    pub length: u64,
    pub position: u64,
    pub art: bool,
}

impl Default for SpotifyState {
    fn default() -> Self {
        Self {
            running: false,
            playing: false,
            title: String::new(),
            artist: String::new(),
            length: 0,
            position: 0,
            art: false,
        }
    }
}

pub fn lan_ip() -> String {
    UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| {
            s.connect("192.0.2.1:9")?;
            s.local_addr()
        })
        .map(|addr| addr.ip().to_string())
        .unwrap_or_else(|_| "127.0.0.1".into())
}

struct StatsMonitor {
    sys: System,
    networks: Networks,
    components: Components,
    last_at: Instant,
    cached_payload: Option<(Instant, SystemStatsPayload)>,
    cached_gpu: Option<(Instant, Option<GpuStats>)>,
}

static STATS: OnceLock<Mutex<StatsMonitor>> = OnceLock::new();

pub fn collect_stats(rev: String) -> SystemStatsPayload {
    let mtx = STATS.get_or_init(|| {
        let mut sys = System::new_with_specifics(
            RefreshKind::nothing()
                .with_cpu(CpuRefreshKind::everything())
                .with_memory(MemoryRefreshKind::everything()),
        );
        sys.refresh_cpu_usage();
        sys.refresh_memory();
        let networks = Networks::new_with_refreshed_list();
        let components = Components::new_with_refreshed_list();
        Mutex::new(StatsMonitor {
            sys,
            networks,
            components,
            last_at: Instant::now(),
            cached_payload: None,
            cached_gpu: None,
        })
    });

    let mut st = mtx.lock().unwrap();
    let now = Instant::now();
    if let Some((at, ref payload)) = st.cached_payload {
        if now.duration_since(at) < Duration::from_millis(900) {
            let mut copy = payload.clone();
            copy.rev = rev;
            return copy;
        }
    }

    st.sys.refresh_cpu_usage();
    st.sys.refresh_memory();
    st.networks.refresh(false);
    st.components.refresh(false);

    let elapsed = now.duration_since(st.last_at).as_secs_f64().max(0.1);
    st.last_at = now;

    let mut rx_bytes = 0u64;
    let mut tx_bytes = 0u64;
    for (name, data) in &st.networks {
        let lower = name.to_ascii_lowercase();
        if lower == "lo" || lower.starts_with("loopback") {
            continue;
        }
        rx_bytes = rx_bytes.saturating_add(data.received());
        tx_bytes = tx_bytes.saturating_add(data.transmitted());
    }

    let load = f64::from(st.sys.global_cpu_usage()).clamp(0.0, 100.0);
    let temp = cpu_temp_from_components(&st.components).or_else(os_cpu_temp);

    let total_mem = st.sys.total_memory() as f64 / (1024.0 * 1024.0 * 1024.0);
    let avail_mem = st.sys.available_memory() as f64 / (1024.0 * 1024.0 * 1024.0);
    let used_mem = (total_mem - avail_mem).max(0.0);

    let gpu = match st.cached_gpu {
        Some((at, ref g)) if now.duration_since(at) < Duration::from_millis(1400) => g.clone(),
        _ => {
            let g = query_nvidia_gpu();
            st.cached_gpu = Some((now, g.clone()));
            g
        }
    };

    let sys_ctl = system_state();
    let payload = SystemStatsPayload {
        cpu: CpuStats { load, temp },
        gpu,
        mem: MemStats {
            used: used_mem,
            total: total_mem.max(0.1),
        },
        net: NetStats {
            down: rx_bytes as f64 / elapsed,
            up: tx_bytes as f64 / elapsed,
        },
        mic_muted: sys_ctl.mic_muted,
        sound_muted: sys_ctl.sound_muted,
        rev: rev.clone(),
    };
    st.cached_payload = Some((now, payload.clone()));
    payload
}

fn cpu_temp_from_components(components: &Components) -> Option<f64> {
    let mut fallback: Option<f64> = None;
    for comp in components {
        let Some(t) = comp.temperature() else { continue };
        let t = f64::from(t);
        if !(1.0..=150.0).contains(&t) {
            continue;
        }
        let lbl = comp.label().to_ascii_lowercase();
        if lbl.contains("tctl")
            || lbl.contains("tdie")
            || lbl.contains("package")
            || lbl.contains("cpu")
            || lbl.contains("k10temp")
            || lbl.contains("coretemp")
        {
            return Some(t);
        }
        if fallback.is_none() {
            fallback = Some(t);
        }
    }
    fallback
}

fn query_nvidia_gpu() -> Option<GpuStats> {
    let mut cmd = std::process::Command::new("nvidia-smi");
    cmd.args([
        "--query-gpu=utilization.gpu,temperature.gpu,memory.used,memory.total",
        "--format=csv,noheader,nounits",
    ]);
    hide_window(&mut cmd);
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let line = String::from_utf8_lossy(&out.stdout);
    let first = line.lines().next()?;
    let parts: Vec<f64> = first
        .split(',')
        .filter_map(|s| s.trim().parse::<f64>().ok())
        .collect();
    if parts.len() < 4 {
        return None;
    }
    Some(GpuStats {
        load: parts[0],
        temp: Some(parts[1]),
        used: parts[2] / 1024.0,
        total: (parts[3] / 1024.0).max(0.1),
    })
}

pub fn hide_window(cmd: &mut std::process::Command) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    #[cfg(not(target_os = "windows"))]
    let _ = cmd;
}

pub fn fetch_http_bytes(url: &str) -> Option<(Vec<u8>, &'static str)> {
    if let Some(path) = url.strip_prefix("file://") {
        let decoded = urlencoding::decode(path).ok()?;
        let data = std::fs::read(decoded.as_ref()).ok()?;
        let ctype = if decoded.ends_with(".png") {
            "image/png"
        } else {
            "image/jpeg"
        };
        return Some((data, ctype));
    }
    if url.starts_with("http://") || url.starts_with("https://") {
        let resp = ureq::get(url)
            .timeout(Duration::from_secs(5))
            .call()
            .ok()?;
        let ctype = if resp
            .content_type()
            .to_ascii_lowercase()
            .contains("png")
            || url.ends_with(".png")
        {
            "image/png"
        } else {
            "image/jpeg"
        };
        use std::io::Read;
        let mut buf = Vec::new();
        resp.into_reader()
            .take(8 * 1024 * 1024)
            .read_to_end(&mut buf)
            .ok()?;
        return Some((buf, ctype));
    }
    None
}

static ART_CACHE: OnceLock<Mutex<(Option<String>, Option<(Vec<u8>, &'static str)>)>> = OnceLock::new();

pub fn cached_art_fetch(url: &str) -> Option<(Vec<u8>, &'static str)> {
    let mtx = ART_CACHE.get_or_init(|| Mutex::new((None, None)));
    {
        let g = mtx.lock().unwrap();
        if g.0.as_deref() == Some(url) {
            return g.1.clone();
        }
    }
    let fetched = fetch_http_bytes(url);
    let mut g = mtx.lock().unwrap();
    if fetched.is_some() {
        *g = (Some(url.to_string()), fetched.clone());
    }
    fetched
}

static APP_CACHE: OnceLock<Mutex<(Instant, Vec<DesktopApp>)>> = OnceLock::new();

pub fn list_apps() -> Vec<DesktopApp> {
    let mtx = APP_CACHE.get_or_init(|| Mutex::new((Instant::now() - Duration::from_secs(3600), Vec::new())));
    {
        let g = mtx.lock().unwrap();
        if !g.1.is_empty() && g.0.elapsed() < Duration::from_secs(30) {
            return g.1.clone();
        }
    }
    let fresh = os_list_apps();
    let mut g = mtx.lock().unwrap();
    *g = (Instant::now(), fresh.clone());
    fresh
}

pub fn warm_caches() {
    std::thread::spawn(|| {
        let _ = list_apps();
        let _ = system_state();
    });
}

static ICON_CACHE: OnceLock<Mutex<HashMap<String, Option<IconData>>>> = OnceLock::new();

pub fn load_icon(name_or_app: &str, is_app: bool, themes: &[&str]) -> Option<IconData> {
    if name_or_app.is_empty() {
        return None;
    }
    let key = format!("{}:{}:{}", if is_app { 'a' } else { 'n' }, themes.join(","), name_or_app);
    let mtx = ICON_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    {
        let g = mtx.lock().unwrap();
        if let Some(cached) = g.get(&key) {
            return cached.clone();
        }
    }
    let loaded = os_load_icon(name_or_app, is_app, themes);
    let mut g = mtx.lock().unwrap();
    if g.len() > 2048 {
        g.clear();
    }
    g.insert(key, loaded.clone());
    loaded
}

pub fn find_adb() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    let bin = "adb.exe";
    #[cfg(not(target_os = "windows"))]
    let bin = "adb";

    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let candidate = dir.join(bin);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    let mut extra = Vec::new();
    #[cfg(target_os = "linux")]
    {
        extra.push(PathBuf::from("/opt/android-sdk/platform-tools").join(bin));
        extra.push(PathBuf::from("/usr/lib/android-sdk/platform-tools").join(bin));
        if let Some(home) = std::env::var_os("HOME") {
            let h = PathBuf::from(home);
            extra.push(h.join("Android/Sdk/platform-tools").join(bin));
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            let h = PathBuf::from(home);
            extra.push(h.join("Library/Android/sdk/platform-tools").join(bin));
        }
        extra.push(PathBuf::from("/opt/homebrew/bin").join(bin));
        extra.push(PathBuf::from("/usr/local/bin").join(bin));
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            extra.push(PathBuf::from(local).join("Android/Sdk/platform-tools").join(bin));
        }
        extra.push(PathBuf::from(r"C:\platform-tools").join(bin));
    }

    extra.into_iter().find(|p| p.is_file())
}

pub fn open_config_window(url: &str, data_dir: &Path) {
    let browser_candidates: &[&str] = {
        #[cfg(target_os = "linux")]
        { &["google-chrome-stable", "google-chrome", "chromium", "chromium-browser", "brave", "microsoft-edge"] }
        #[cfg(target_os = "macos")]
        { &[
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            "/Applications/Chromium.app/Contents/MacOS/Chromium",
        ] }
        #[cfg(target_os = "windows")]
        { &[
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
            r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
            r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe",
        ] }
    };

    let profile = data_dir.join("config-browser-profile");
    let _ = std::fs::create_dir_all(&profile);

    for b in browser_candidates {
        let exists = if Path::new(b).is_absolute() {
            Path::new(b).is_file()
        } else {
            which_in_path(b).is_some()
        };
        if !exists {
            continue;
        }
        let mut cmd = std::process::Command::new(b);
        cmd.args([
            format!("--app={url}"),
            format!("--user-data-dir={}", profile.display()),
            "--window-size=1160,820".into(),
            "--class=phone-deck-config".into(),
            "--no-first-run".into(),
            "--no-default-browser-check".into(),
            "--disable-background-mode".into(),
        ]);
        if let Ok(mut child) = cmd.spawn() {
            let _ = child.wait();
            return;
        }
    }

    // Fallback to OS default browser
    #[cfg(target_os = "linux")]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(target_os = "windows")]
    {
        let mut cmd = std::process::Command::new("cmd");
        cmd.args(["/C", "start", "", url]);
        hide_window(&mut cmd);
        let _ = cmd.spawn();
    }
}

pub fn which_in_path(bin: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&paths) {
        let p = dir.join(bin);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

pub fn launch_command(args: &[String]) -> Result<(), String> {
    let (prog, rest) = args
        .split_first()
        .ok_or_else(|| "empty command".to_string())?;
    let mut cmd = std::process::Command::new(prog);
    cmd.args(rest)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    hide_window(&mut cmd);
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("failed to run {prog}: {e}"))
}

// Re-export OS implementations
#[cfg(target_os = "linux")]
pub use linux::*;
#[cfg(target_os = "macos")]
pub use macos::*;
#[cfg(target_os = "windows")]
pub use windows::*;
