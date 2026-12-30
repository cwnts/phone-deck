use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::config::{self, DECK_PORT};
use crate::platform;
use crate::qr;

static KIOSK_APK: &[u8] = include_bytes!("../Software/Phone Kiosk App/deck.apk");
static APP_APK: &[u8] = include_bytes!("../Software/Phone App/phone-deck-app.apk");
const KIOSK_PKG: &str = "com.deck.kiosk";
const KIOSK_ADMIN: &str = "com.deck.kiosk/.AdminReceiver";
const KIOSK_ACTIVITY: &str = "com.deck.kiosk/.MainActivity";
const APP_PKG: &str = "com.deck.app";
const APP_ACTIVITY: &str = "com.deck.app/.MainActivity";

fn step(msg: &str) {
    println!("\n== {msg} ==");
}

fn adb_cmd(adb: &Path, args: &[&str]) -> Result<std::process::Output, String> {
    let mut cmd = Command::new(adb);
    cmd.args(args);
    platform::hide_window(&mut cmd);
    cmd.output().map_err(|e| format!("adb failed: {e}"))
}

fn install_stable_binary(data_dir: &Path) -> Result<PathBuf, String> {
    let current = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let bin_dir = data_dir.join("bin");
    fs::create_dir_all(&bin_dir).map_err(|e| e.to_string())?;
    let fname = if cfg!(target_os = "windows") {
        "phone-deck.exe"
    } else {
        "phone-deck"
    };
    let dest = bin_dir.join(fname);
    if current != dest {
        // On Windows/Unix, replace atomically where possible
        let tmp = bin_dir.join(format!("{fname}.new"));
        fs::copy(&current, &tmp).map_err(|e| format!("copy binary to {}: {e}", tmp.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755))
                .map_err(|e| e.to_string())?;
        }
        if fs::rename(&tmp, &dest).is_err() {
            // If running binary is locked on Windows, fallback to direct path if identical or report
            let _ = fs::remove_file(&tmp);
            if !dest.exists() {
                fs::copy(&current, &dest).map_err(|e| format!("copy binary: {e}"))?;
            }
        }
    }
    Ok(dest)
}

pub fn install_pc(no_autostart: bool) -> Result<(PathBuf, PathBuf, String), String> {
    let data_dir = config::data_dir();
    config::ensure_default_buttons(&data_dir)?;
    let token = config::load_or_create_token(&data_dir)?;
    let stable_bin = install_stable_binary(&data_dir)?;

    step("Installing Phone Deck Config app on PC");
    let app_msg = platform::install_desktop_config_app(&stable_bin, &data_dir)?;
    println!("  {app_msg}");

    if !no_autostart {
        step("Installing & starting Phone Deck host service");
        let svc_msg = platform::install_service(&stable_bin)?;
        println!("  {svc_msg}");
    }

    let pair_url = format!("http://{}:{DECK_PORT}/pair?t={token}", platform::lan_ip());
    Ok((data_dir, stable_bin, pair_url))
}

pub fn inject_phone(pair_url: &str, reboot: bool, app_mode: bool) -> Result<(), String> {
    step("Checking ADB");
    let adb = platform::find_adb().ok_or_else(|| {
        "ADB (Android Debug Bridge) was not found in PATH or standard SDK folders.\n\
         Install Android platform-tools first:\n\
         - Linux (Arch/CachyOS): sudo pacman -S android-tools\n\
         - Linux (Debian/Ubuntu): sudo apt install adb\n\
         - macOS: brew install android-platform-tools\n\
         - Windows: winget install Google.PlatformTools"
            .to_string()
    })?;
    println!("  using {}", adb.display());

    step("Checking connected Android device");
    let state = String::from_utf8_lossy(&adb_cmd(&adb, &["get-state"])?.stdout)
        .trim()
        .to_string();
    if state != "device" {
        let dev_out = String::from_utf8_lossy(&adb_cmd(&adb, &["devices", "-l"])?.stdout).to_string();
        return Err(format!(
            "No authorized Android device ready (state: {}).\n\
             Make sure:\n\
             1. USB debugging is enabled in Developer options.\n\
             2. The phone is plugged in via USB.\n\
             3. You tapped 'Allow' (and 'Always allow') on the USB debugging prompt.\n\n\
             adb devices:\n{dev_out}",
            if state.is_empty() { "disconnected" } else { &state }
        ));
    }

    let sdk_str = String::from_utf8_lossy(
        &adb_cmd(&adb, &["shell", "getprop", "ro.build.version.sdk"])?.stdout,
    )
    .trim()
    .to_string();
    let sdk: u32 = sdk_str.parse().unwrap_or(0);
    let model = String::from_utf8_lossy(
        &adb_cmd(&adb, &["shell", "getprop", "ro.product.model"])?.stdout,
    )
    .trim()
    .to_string();
    println!("  device: {model} (Android API {sdk})");
    if sdk < 21 {
        return Err(format!(
            "Android API {sdk} is too old; Phone Deck requires Android 5.0 (API 21) or newer."
        ));
    }

    if app_mode {
        step("Installing Phone Deck Android app (non-kiosk)");
        let tmp_apk = std::env::temp_dir().join("phone-deck-app.apk");
        fs::write(&tmp_apk, APP_APK)
            .map_err(|e| format!("write temp apk {}: {e}", tmp_apk.display()))?;
        let apk_str = tmp_apk.to_string_lossy().into_owned();
        let inst = adb_cmd(&adb, &["install", "-r", &apk_str])?;
        let _ = fs::remove_file(&tmp_apk);
        let inst_combined = format!(
            "{}\n{}",
            String::from_utf8_lossy(&inst.stdout),
            String::from_utf8_lossy(&inst.stderr)
        );
        if !inst.status.success() {
            return Err(format!("Failed to install Android app:\n{inst_combined}"));
        }
        println!("  installed {APP_PKG}");

        step("Pairing & launching Phone Deck app");
        let launch = adb_cmd(
            &adb,
            &[
                "shell",
                "am",
                "start",
                "-n",
                APP_ACTIVITY,
                "--es",
                "pair_url",
                pair_url,
            ],
        )?;
        let launch_err = String::from_utf8_lossy(&launch.stderr);
        if !launch.status.success() || launch_err.contains("Error:") {
            return Err(format!(
                "Installed {APP_PKG}, but failed to launch it (if this phone is currently locked in Kiosk mode, disable kiosk lock first):\n{launch_err}"
            ));
        }
        println!("  paired and launched on {model} (normal app mode — press Back anytime for settings/exit)");
        return Ok(());
    }

    step("Verifying strict kiosk prerequisites");
    let owners_out = String::from_utf8_lossy(
        &adb_cmd(&adb, &["shell", "dumpsys", "device_policy"])?.stdout,
    )
    .to_string();
    let already_owner = owners_out.contains("com.deck.kiosk/.AdminReceiver")
        || owners_out.contains("com.deck.kiosk/com.deck.kiosk.AdminReceiver");

    if !already_owner {
        if owners_out.contains("Device Owner:") && !owners_out.contains("Device Owner: null") {
            return Err(
                "This phone already has a different Device Owner app configured.\n\
                 Factory reset the phone (with no Google/work accounts added) to use Phone Deck kiosk mode, or run `phone-deck setup --app` to install the non-kiosk app instead."
                    .into(),
            );
        }

        let accts_out = String::from_utf8_lossy(
            &adb_cmd(&adb, &["shell", "dumpsys", "account"])?.stdout,
        )
        .to_string();
        let acct_count = accts_out.lines().filter(|l| l.contains("Account {")).count();

        let users_out = String::from_utf8_lossy(
            &adb_cmd(&adb, &["shell", "pm", "list", "users"])?.stdout,
        )
        .to_string();
        let user_count = users_out.lines().filter(|l| l.contains("UserInfo{")).count();

        if acct_count > 0 || user_count > 1 {
            return Err(format!(
                "Strict kiosk requirements not met on {model}:\n\
                 - Accounts found: {acct_count} (must be 0)\n\
                 - Android user profiles found: {user_count} (must be 1)\n\n\
                 Android blocks Device Owner kiosk lock if any Google/user account or secondary profile exists.\n\
                 Either:\n\
                 - Remove all accounts / factory reset and rerun `phone-deck setup`, OR\n\
                 - Run `phone-deck setup --app` to install the standard non-kiosk Android app instead."
            ));
        }
        println!("  device eligible (0 accounts, single user)");
    } else {
        println!("  com.deck.kiosk is already Device Owner");
    }

    step("Injecting Phone Deck kiosk APK");
    let tmp_apk = std::env::temp_dir().join("phone-deck-kiosk.apk");
    fs::write(&tmp_apk, KIOSK_APK)
        .map_err(|e| format!("write temp apk {}: {e}", tmp_apk.display()))?;
    let apk_str = tmp_apk.to_string_lossy().into_owned();
    let inst = adb_cmd(&adb, &["install", "-r", &apk_str])?;
    let _ = fs::remove_file(&tmp_apk);
    let inst_combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&inst.stdout),
        String::from_utf8_lossy(&inst.stderr)
    );
    if !inst.status.success() {
        if already_owner && inst_combined.contains("INSTALL_FAILED_UPDATE_INCOMPATIBLE") {
            println!("  existing Device Owner APK uses a different signing key (cannot overwrite in place); keeping existing kiosk app and updating pairing URL.");
        } else {
            return Err(format!(
                "Failed to install kiosk APK:\n{inst_combined}\n\
                 (If an older version signed with a different key is installed, uninstall it first if not Device Owner.)"
            ));
        }
    } else {
        println!("  installed {KIOSK_PKG}");
    }

    if !already_owner {
        step("Locking Device Owner kiosk mode");
        let dpm = adb_cmd(&adb, &["shell", "dpm", "set-device-owner", KIOSK_ADMIN])?;
        let dpm_out = format!(
            "{}\n{}",
            String::from_utf8_lossy(&dpm.stdout),
            String::from_utf8_lossy(&dpm.stderr)
        );
        if !dpm.status.success() || !dpm_out.contains("Success") {
            return Err(format!(
                "Could not set Device Owner ({KIOSK_ADMIN}):\n{dpm_out}\n\
                 Verify no accounts or work profiles exist on the device and retry."
            ));
        }
        println!("  device owner locked");
    }

    step("Configuring kiosk display & pairing URL");
    let _ = adb_cmd(
        &adb,
        &["shell", "cmd", "package", "set-home-activity", KIOSK_ACTIVITY],
    );
    let _ = adb_cmd(
        &adb,
        &[
            "shell",
            "wm fixed-to-user-rotation enabled && wm user-rotation lock 1 && \
             settings put system screen_brightness_mode 0 && settings put system screen_brightness 255 && \
             settings put global policy_control immersive.full=*",
        ],
    );
    let launch = adb_cmd(
        &adb,
        &[
            "shell",
            "am",
            "start",
            "-n",
            KIOSK_ACTIVITY,
            "--es",
            "pair_url",
            pair_url,
        ],
    )?;
    if !launch.status.success() {
        return Err(format!(
            "Failed to launch kiosk activity: {}",
            String::from_utf8_lossy(&launch.stderr)
        ));
    }
    println!("  paired and launched on {model}");

    if reboot {
        step("Rebooting phone into kiosk mode");
        let _ = adb_cmd(&adb, &["reboot"]);
    }
    Ok(())
}

pub fn run_setup(
    pc_only: bool,
    phone_only: bool,
    no_autostart: bool,
    reboot: bool,
    app_mode: bool,
) -> Result<(), String> {
    let (data_dir, stable_bin, pair_url) = if phone_only {
        let dir = config::data_dir();
        let tok = config::load_or_create_token(&dir)?;
        let url = format!("http://{}:{DECK_PORT}/pair?t={tok}", platform::lan_ip());
        (dir, std::env::current_exe().map_err(|e| e.to_string())?, url)
    } else {
        install_pc(no_autostart)?
    };

    if !pc_only {
        inject_phone(&pair_url, reboot, app_mode)?;
    }

    step("Setup complete");
    println!("Data directory : {}", data_dir.display());
    println!("Installed binary: {}", stable_bin.display());
    println!("Host service    : {}", if platform::service_active() { "running" } else { "installed" });
    println!("Pair URL        : {pair_url}");
    println!("\n{}", qr::qr_ansi(&pair_url));
    println!("Open `{} config` (or launch Phone Deck Config from your apps menu) to customize buttons and themes.", stable_bin.display());
    Ok(())
}

pub fn run_status() -> Result<(), String> {
    let dir = config::data_dir();
    let tok = config::token_path(&dir);
    let ip = platform::lan_ip();
    println!("Data dir      : {}", dir.display());
    println!("Config exists : {}", config::buttons_path(&dir).exists());
    println!("Token exists  : {}", tok.exists());
    println!("Host active   : {}", platform::service_active());
    if tok.exists() {
        if let Ok(t) = config::load_or_create_token(&dir) {
            println!("Pair URL      : http://{ip}:{DECK_PORT}/pair?t={t}");
        }
    }
    println!(
        "ADB path      : {}",
        platform::find_adb()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "not found".into())
    );
    Ok(())
}

pub fn run_uninstall(purge: bool) -> Result<(), String> {
    let removed = platform::uninstall_pc()?;
    for item in removed {
        println!("Removed: {item}");
    }
    let dir = config::data_dir();
    let bin_dir = dir.join("bin");
    if bin_dir.exists() {
        let _ = fs::remove_dir_all(&bin_dir);
    }
    if purge && dir.exists() {
        fs::remove_dir_all(&dir).map_err(|e| format!("remove {}: {e}", dir.display()))?;
        println!("Purged data directory: {}", dir.display());
    }
    println!("Phone Deck PC components uninstalled.");
    Ok(())
}
