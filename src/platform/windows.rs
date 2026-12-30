use crate::platform::{
    cached_art_fetch, hide_window, DesktopApp, IconData, SpotifyState, SystemControlState,
};
use std::collections::BTreeMap;
use std::fs;
use std::net::{SocketAddr, TcpStream};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::core::PCWSTR;
use windows::Win32::Foundation::BOOL;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{eCapture, eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
    VIRTUAL_KEY, VK_0, VK_1, VK_2, VK_3, VK_4, VK_5, VK_6, VK_7, VK_8, VK_9, VK_A, VK_B, VK_BACK,
    VK_C, VK_D, VK_DELETE, VK_DOWN, VK_E, VK_END, VK_ESCAPE, VK_F, VK_F1, VK_F10, VK_F11, VK_F12,
    VK_F2, VK_F3, VK_F4, VK_F5, VK_F6, VK_F7, VK_F8, VK_F9, VK_G, VK_H, VK_HOME, VK_I, VK_INSERT,
    VK_J, VK_K, VK_L, VK_LEFT, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_M, VK_MEDIA_NEXT_TRACK,
    VK_MEDIA_PLAY_PAUSE, VK_MEDIA_PREV_TRACK, VK_N, VK_NEXT, VK_O, VK_P, VK_PRIOR, VK_Q, VK_R,
    VK_RCONTROL, VK_RETURN, VK_RIGHT, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_S, VK_SNAPSHOT, VK_SPACE,
    VK_T, VK_TAB, VK_U, VK_UP, VK_V, VK_VOLUME_DOWN, VK_VOLUME_MUTE, VK_VOLUME_UP, VK_W, VK_X,
    VK_Y, VK_Z, VK_LCONTROL,
};
use windows::Win32::UI::Shell::{SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON};
use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, ICONINFO};

pub fn os_cpu_temp() -> Option<f64> {
    None
}

fn to_wide(s: &Path) -> Vec<u16> {
    s.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

fn start_menu_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(pd) = std::env::var_os("ProgramData") {
        dirs.push(PathBuf::from(pd).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    if let Some(ad) = std::env::var_os("APPDATA") {
        dirs.push(PathBuf::from(ad).join(r"Microsoft\Windows\Start Menu\Programs"));
    }
    if let Some(up) = std::env::var_os("USERPROFILE") {
        dirs.push(PathBuf::from(up).join("Desktop"));
    }
    dirs
}

fn walk_shortcuts(root: &Path, base: &Path, out: &mut BTreeMap<String, (String, PathBuf)>) {
    let Ok(entries) = fs::read_dir(root) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk_shortcuts(&path, base, out);
            continue;
        }
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ext != "lnk" && ext != "url" {
            continue;
        }
        let Some(stem) = path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(str::to_string)
        else {
            continue;
        };
        let lower = stem.to_ascii_lowercase();
        if lower.contains("uninstall") || lower.contains("readme") || lower.contains("help") {
            continue;
        }
        let rel = path
            .strip_prefix(base)
            .unwrap_or(&path)
            .with_extension("")
            .to_string_lossy()
            .replace('\\', "/");
        out.entry(rel).or_insert_with(|| (stem, path));
    }
}

fn shortcut_map() -> BTreeMap<String, (String, PathBuf)> {
    let mut out = BTreeMap::new();
    for dir in start_menu_dirs() {
        walk_shortcuts(&dir, &dir, &mut out);
    }
    out
}

pub fn os_list_apps() -> Vec<DesktopApp> {
    let mut apps: Vec<DesktopApp> = shortcut_map()
        .into_iter()
        .map(|(id, (name, path))| DesktopApp {
            id,
            name,
            icon: path.to_string_lossy().into_owned(),
        })
        .collect();
    apps.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    apps
}

pub fn resolve_app_meta(app_id: &str) -> Option<(String, String)> {
    let map = shortcut_map();
    if let Some((name, path)) = map.get(app_id) {
        return Some((name.clone(), path.to_string_lossy().into_owned()));
    }
    let p = Path::new(app_id);
    if p.is_file() {
        let name = p
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(app_id)
            .to_string();
        return Some((name, app_id.to_string()));
    }
    None
}

fn extract_file_icon_png(path: &Path) -> Option<Vec<u8>> {
    unsafe {
        let co_hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        let wide = to_wide(path);
        let mut shfi = SHFILEINFOW::default();
        let res = SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            Default::default(),
            Some(&mut shfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        );
        if res == 0 || shfi.hIcon.is_invalid() {
            if co_hr.is_ok() {
                CoUninitialize();
            }
            return None;
        }
        let hicon = shfi.hIcon;
        let mut info = ICONINFO::default();
        let ok = GetIconInfo(hicon, &mut info).is_ok();
        let mut png_bytes = None;
        if ok && !info.hbmColor.is_invalid() {
            let mut bm = BITMAP::default();
            if GetObjectW(
                info.hbmColor,
                std::mem::size_of::<BITMAP>() as i32,
                Some((&mut bm as *mut BITMAP).cast()),
            ) > 0
            {
                let w = bm.bmWidth.max(1) as u32;
                let h = bm.bmHeight.max(1) as u32;
                let hdc = CreateCompatibleDC(None);
                if !hdc.is_invalid() {
                    let mut bi = BITMAPINFO::default();
                    bi.bmiHeader = BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: w as i32,
                        biHeight: -(h as i32), // top-down
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    };
                    let mut bgra = vec![0u8; (w * h * 4) as usize];
                    let lines = GetDIBits(
                        hdc,
                        info.hbmColor,
                        0,
                        h,
                        Some(bgra.as_mut_ptr().cast()),
                        &mut bi,
                        DIB_RGB_COLORS,
                    );
                    let _ = DeleteDC(hdc);
                    if lines > 0 {
                        // BGRA -> RGBA
                        for px in bgra.chunks_exact_mut(4) {
                            px.swap(0, 2);
                        }
                        let mut out = Vec::new();
                        let encoded = {
                            let mut enc = png::Encoder::new(&mut out, w, h);
                            enc.set_color(png::ColorType::Rgba);
                            enc.set_depth(png::BitDepth::Eight);
                            enc.write_header()
                                .ok()
                                .is_some_and(|mut wr| wr.write_image_data(&bgra).is_ok())
                        };
                        if encoded {
                            png_bytes = Some(out);
                        }
                    }
                }
            }
        }
        if !info.hbmColor.is_invalid() {
            let _ = DeleteObject(info.hbmColor);
        }
        if !info.hbmMask.is_invalid() {
            let _ = DeleteObject(info.hbmMask);
        }
        let _ = DestroyIcon(hicon);
        if co_hr.is_ok() {
            CoUninitialize();
        }
        png_bytes
    }
}

pub fn os_load_icon(name_or_app: &str, is_app: bool, _themes: &[&str]) -> Option<IconData> {
    let target = if is_app {
        resolve_app_meta(name_or_app).map(|m| m.1)?
    } else {
        name_or_app.to_string()
    };
    let p = Path::new(&target);
    if p.is_file() {
        let ext = p
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if ext == "png" || ext == "svg" || ext == "jpg" {
            let bytes = fs::read(p).ok()?;
            let ctype = if ext == "svg" {
                "image/svg+xml"
            } else if ext == "jpg" {
                "image/jpeg"
            } else {
                "image/png"
            };
            return Some(IconData {
                bytes,
                content_type: ctype,
            });
        }
        if let Some(bytes) = extract_file_icon_png(p) {
            return Some(IconData {
                bytes,
                content_type: "image/png",
            });
        }
    }
    None
}

pub fn launch_app(app_id: &str) -> Result<(), String> {
    let (_, path) =
        resolve_app_meta(app_id).ok_or_else(|| format!("{app_id} isn't installed on the PC"))?;
    let mut cmd = Command::new("cmd");
    cmd.args(["/C", "start", "", &path])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    hide_window(&mut cmd);
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("failed to launch {app_id}: {e}"))
}

// ---------- Keyboard (SendInput) ----------

fn lookup_vk(name: &str) -> Option<(VIRTUAL_KEY, bool)> {
    let k = name.trim().to_ascii_lowercase();
    let vk = match k.as_str() {
        "ctrl" | "leftctrl" => (VK_LCONTROL, false),
        "rightctrl" => (VK_RCONTROL, true),
        "shift" | "leftshift" => (VK_LSHIFT, false),
        "rightshift" => (VK_RSHIFT, false),
        "alt" | "leftalt" => (VK_LMENU, false),
        "rightalt" => (VK_RMENU, true),
        "super" | "meta" | "win" | "leftmeta" => (VK_LWIN, true),
        "rightmeta" => (VK_RWIN, true),
        "esc" | "escape" => (VK_ESCAPE, false),
        "enter" | "return" => (VK_RETURN, false),
        "tab" => (VK_TAB, false),
        "space" => (VK_SPACE, false),
        "backspace" => (VK_BACK, false),
        "delete" | "del" => (VK_DELETE, true),
        "insert" => (VK_INSERT, true),
        "home" => (VK_HOME, true),
        "end" => (VK_END, true),
        "pageup" => (VK_PRIOR, true),
        "pagedown" => (VK_NEXT, true),
        "up" => (VK_UP, true),
        "down" => (VK_DOWN, true),
        "left" => (VK_LEFT, true),
        "right" => (VK_RIGHT, true),
        "print" | "sysrq" => (VK_SNAPSHOT, true),
        "playpause" => (VK_MEDIA_PLAY_PAUSE, true),
        "nextsong" => (VK_MEDIA_NEXT_TRACK, true),
        "previoussong" => (VK_MEDIA_PREV_TRACK, true),
        "volumeup" => (VK_VOLUME_UP, true),
        "volumedown" => (VK_VOLUME_DOWN, true),
        "mute" => (VK_VOLUME_MUTE, true),
        "micmute" => (VK_VOLUME_MUTE, true),
        "a" => (VK_A, false),
        "b" => (VK_B, false),
        "c" => (VK_C, false),
        "d" => (VK_D, false),
        "e" => (VK_E, false),
        "f" => (VK_F, false),
        "g" => (VK_G, false),
        "h" => (VK_H, false),
        "i" => (VK_I, false),
        "j" => (VK_J, false),
        "k" => (VK_K, false),
        "l" => (VK_L, false),
        "m" => (VK_M, false),
        "n" => (VK_N, false),
        "o" => (VK_O, false),
        "p" => (VK_P, false),
        "q" => (VK_Q, false),
        "r" => (VK_R, false),
        "s" => (VK_S, false),
        "t" => (VK_T, false),
        "u" => (VK_U, false),
        "v" => (VK_V, false),
        "w" => (VK_W, false),
        "x" => (VK_X, false),
        "y" => (VK_Y, false),
        "z" => (VK_Z, false),
        "0" => (VK_0, false),
        "1" => (VK_1, false),
        "2" => (VK_2, false),
        "3" => (VK_3, false),
        "4" => (VK_4, false),
        "5" => (VK_5, false),
        "6" => (VK_6, false),
        "7" => (VK_7, false),
        "8" => (VK_8, false),
        "9" => (VK_9, false),
        "f1" => (VK_F1, false),
        "f2" => (VK_F2, false),
        "f3" => (VK_F3, false),
        "f4" => (VK_F4, false),
        "f5" => (VK_F5, false),
        "f6" => (VK_F6, false),
        "f7" => (VK_F7, false),
        "f8" => (VK_F8, false),
        "f9" => (VK_F9, false),
        "f10" => (VK_F10, false),
        "f11" => (VK_F11, false),
        "f12" => (VK_F12, false),
        _ => return None,
    };
    Some(vk)
}

pub fn validate_key_combo(combo: &str) -> Result<(), String> {
    for part in combo.split('+') {
        if lookup_vk(part).is_none() {
            return Err(format!("unknown key \"{part}\" in \"{combo}\""));
        }
    }
    Ok(())
}

pub fn press_keys(combos: &[String]) -> Result<(), String> {
    for combo in combos {
        let mut vks = Vec::new();
        for part in combo.split('+') {
            vks.push(lookup_vk(part).ok_or_else(|| format!("unknown key {part}"))?);
        }
        let mut inputs = Vec::with_capacity(vks.len() * 2);
        for &(vk, ext) in &vks {
            inputs.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: vk,
                        dwFlags: if ext { KEYEVENTF_EXTENDEDKEY } else { Default::default() },
                        ..Default::default()
                    },
                },
            });
        }
        for &(vk, ext) in vks.iter().rev() {
            let flags = KEYEVENTF_KEYUP | if ext { KEYEVENTF_EXTENDEDKEY } else { Default::default() };
            inputs.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: vk,
                        dwFlags: flags,
                        ..Default::default()
                    },
                },
            });
        }
        unsafe {
            SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    Ok(())
}

// ---------- Audio (WASAPI Core Audio) & Brightness (WMI) ----------

fn with_endpoint<F, T>(capture: bool, f: F) -> Option<T>
where
    F: FnOnce(&IAudioEndpointVolume) -> windows::core::Result<T>,
{
    unsafe {
        let co_hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        let res = (|| -> windows::core::Result<T> {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let flow = if capture { eCapture } else { eRender };
            let device = enumerator.GetDefaultAudioEndpoint(flow, eConsole)?;
            let vol: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
            f(&vol)
        })();
        if co_hr.is_ok() {
            CoUninitialize();
        }
        res.ok()
    }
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

fn run_ps(script: &str) -> String {
    let mut cmd = Command::new("powershell");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", script]);
    hide_window(&mut cmd);
    cmd.output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

fn refresh_brightness_bg() {
    let out = run_ps("(Get-CimInstance -Namespace root/WMI -ClassName WmiMonitorBrightness | Select-Object -First 1 -ExpandProperty CurrentBrightness)");
    let parsed = out.parse::<u8>().ok().map(|v| v.min(100));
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
            let script = format!("(Get-WmiObject -Namespace root/WMI -Class WmiMonitorBrightnessMethods).WmiSetBrightness(1,{next})");
            let _ = run_ps(&script);
        });
    }
}

pub fn system_state() -> SystemControlState {
    let (volume, sound_muted) = with_endpoint(false, |ep| unsafe {
        let lvl = ep.GetMasterVolumeLevelScalar()?;
        let muted = ep.GetMute()?;
        Ok(((lvl * 100.0).round().clamp(0.0, 100.0) as u8, muted.as_bool()))
    })
    .unwrap_or((0, false));

    let mic_muted = with_endpoint(true, |ep| unsafe {
        Ok(ep.GetMute()?.as_bool())
    })
    .unwrap_or(false);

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
            let v = (value.unwrap_or(0).clamp(0, 100) as f32) / 100.0;
            with_endpoint(false, |ep| unsafe {
                ep.SetMasterVolumeLevelScalar(v, std::ptr::null())
            })
            .ok_or_else(|| "failed to set volume".to_string())
        }
        "brightness" => {
            brightness_set(value.unwrap_or(0).clamp(0, 100) as u8);
            Ok(())
        }
        "sound" => with_endpoint(false, |ep| unsafe {
            let m = ep.GetMute()?.as_bool();
            ep.SetMute(BOOL::from(!m), std::ptr::null())
        })
        .ok_or_else(|| "failed to toggle mute".to_string()),
        "mic" => with_endpoint(true, |ep| unsafe {
            let m = ep.GetMute()?.as_bool();
            ep.SetMute(BOOL::from(!m), std::ptr::null())
        })
        .ok_or_else(|| "failed to toggle mic mute".to_string()),
        other => Err(format!("unknown control {other:?}")),
    }
}

// ---------- Media (SMTC via PowerShell background cache + instant media keys) ----------

static MEDIA_CACHE: OnceLock<Mutex<(Instant, SpotifyState)>> = OnceLock::new();

pub async fn media_state() -> SpotifyState {
    let mtx = MEDIA_CACHE.get_or_init(|| Mutex::new((Instant::now() - Duration::from_secs(60), SpotifyState::default())));
    {
        let g = mtx.lock().unwrap();
        if g.0.elapsed() < Duration::from_millis(1200) {
            return g.1.clone();
        }
    }
    let st = tokio::task::spawn_blocking(query_smtc).await.unwrap_or_default();
    let mut g = mtx.lock().unwrap();
    *g = (Instant::now(), st.clone());
    st
}

fn query_smtc() -> SpotifyState {
    let script = r#"
try {
  Add-Type -AssemblyName System.Runtime.WindowsRuntime
  $asTask = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]
  function Await($op, $t) { $m = $asTask.MakeGenericMethod($t); $task = $m.Invoke($null, @($op)); $task.Wait(1500) | Out-Null; $task.Result }
  $mgr = Await ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager,Windows.Media.Control,ContentType=WindowsRuntime]::RequestAsync()) ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager])
  $s = $mgr.GetCurrentSession()
  if (-not $s) { '{}' ; exit }
  $info = $s.GetPlaybackInfo()
  $props = Await ($s.TryGetMediaPropertiesAsync()) ([Windows.Media.Control.GlobalSystemMediaTransportControlsSessionMediaProperties])
  $tl = $s.GetTimelineProperties()
  $out = @{
    running = $true
    playing = ($info.PlaybackStatus.ToString() -eq 'Playing')
    title = [string]$props.Title
    artist = [string]$props.Artist
    length = [long]($tl.EndTime.TotalMilliseconds * 1000)
    position = [long]($tl.Position.TotalMilliseconds * 1000)
    art = $false
  }
  $out | ConvertTo-Json -Compress
} catch { '{}' }
"#;
    let out = run_ps(script);
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&out) else {
        return SpotifyState::default();
    };
    if !v.get("running").and_then(|x| x.as_bool()).unwrap_or(false) {
        return SpotifyState::default();
    }
    SpotifyState {
        running: true,
        playing: v.get("playing").and_then(|x| x.as_bool()).unwrap_or(false),
        title: v.get("title").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        artist: v.get("artist").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        length: v.get("length").and_then(|x| x.as_u64()).unwrap_or(0),
        position: v.get("position").and_then(|x| x.as_u64()).unwrap_or(0),
        art: false,
    }
}

pub async fn media_art() -> Option<(Vec<u8>, &'static str)> {
    let _ = cached_art_fetch;
    None
}

pub async fn media_action(action: &str) -> Result<(), String> {
    let key = match action {
        "playpause" => "playpause",
        "next" => "nextsong",
        "prev" => "previoussong",
        other => return Err(format!("unknown action {other:?}")),
    };
    press_keys(&[key.to_string()])
}

// ---------- Service & Desktop shortcuts ----------

pub fn service_active() -> bool {
    let addr: SocketAddr = ([127, 0, 0, 1], crate::config::DECK_PORT).into();
    TcpStream::connect_timeout(&addr, Duration::from_millis(250)).is_ok()
}

pub fn restart_service() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let _ = run_ps("Get-CimInstance Win32_Process | Where-Object { $_.Name -like 'phone-deck*' -and $_.CommandLine -like '*serve*' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }");
    spawn_detached_serve(&exe)?;
    Ok(())
}

fn spawn_detached_serve(exe_path: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    Command::new(exe_path)
        .arg("serve")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x08000000 | 0x00000008) // CREATE_NO_WINDOW | DETACHED_PROCESS
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("failed to start phone-deck server: {e}"))
}

pub fn install_service(exe_path: &Path) -> Result<String, String> {
    let startup = PathBuf::from(std::env::var_os("APPDATA").ok_or("APPDATA missing")?)
        .join(r"Microsoft\Windows\Start Menu\Programs\Startup\Phone Deck Server.lnk");
    create_shortcut(&startup, exe_path, "serve", "Phone Deck background server")?;
    if service_active() {
        restart_service()?;
    } else {
        spawn_detached_serve(exe_path)?;
    }
    Ok(format!("Startup entry installed at {} and server started", startup.display()))
}

pub fn install_desktop_config_app(exe_path: &Path, _data_dir: &Path) -> Result<String, String> {
    let start_menu = PathBuf::from(std::env::var_os("APPDATA").ok_or("APPDATA missing")?)
        .join(r"Microsoft\Windows\Start Menu\Programs\Phone Deck Config.lnk");
    create_shortcut(&start_menu, exe_path, "config", "Configure Phone Deck")?;
    if let Some(up) = std::env::var_os("USERPROFILE") {
        let desktop = PathBuf::from(up).join(r"Desktop\Phone Deck Config.lnk");
        let _ = create_shortcut(&desktop, exe_path, "config", "Configure Phone Deck");
    }
    Ok(format!("Shortcuts created at {}", start_menu.display()))
}

fn create_shortcut(lnk: &Path, target: &Path, args: &str, desc: &str) -> Result<(), String> {
    if let Some(parent) = lnk.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let script = format!(
        "$ws = New-Object -ComObject WScript.Shell; $s = $ws.CreateShortcut('{}'); $s.TargetPath = '{}'; $s.Arguments = '{}'; $s.Description = '{}'; $s.WindowStyle = 7; $s.Save()",
        lnk.display().to_string().replace('\'', "''"),
        target.display().to_string().replace('\'', "''"),
        args.replace('\'', "''"),
        desc.replace('\'', "''"),
    );
    let out = run_ps(&script);
    let _ = out;
    if lnk.exists() {
        Ok(())
    } else {
        Err(format!("failed to create shortcut {}", lnk.display()))
    }
}

pub fn uninstall_pc() -> Result<Vec<String>, String> {
    let mut removed = Vec::new();
    let _ = run_ps("Get-CimInstance Win32_Process | Where-Object { $_.Name -like 'phone-deck*' -and $_.CommandLine -like '*serve*' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }");
    if let Some(ad) = std::env::var_os("APPDATA") {
        let p = PathBuf::from(ad).join(r"Microsoft\Windows\Start Menu\Programs");
        for rel in [r"Startup\Phone Deck Server.lnk", "Phone Deck Config.lnk"] {
            let full = p.join(rel);
            if full.exists() && fs::remove_file(&full).is_ok() {
                removed.push(full.display().to_string());
            }
        }
    }
    if let Some(up) = std::env::var_os("USERPROFILE") {
        let d = PathBuf::from(up).join(r"Desktop\Phone Deck Config.lnk");
        if d.exists() && fs::remove_file(&d).is_ok() {
            removed.push(d.display().to_string());
        }
    }
    Ok(removed)
}
