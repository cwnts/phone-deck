# Phone Deck

Turn any spare Android phone (Android 5.0+ / API 21+) into a locked-kiosk Stream Deck and live PC system monitor, complete with a fast native Rust host + configurator, live theme customization, one-command ADB kiosk injector, and a 3D-printable angled desk stand.

![Launcher view on phone](docs/screenshots/launcher-apps.png)

## Features

- **3-Page Touch Interface**:
  - **System Stats**: Live circular gauges for CPU (with temperature), GPU, RAM, and VRAM, plus streaming network download/upload sparklines.
  - **App & Game Launcher**: Fast multi-tab grid (`Apps`, `Games`, or custom pages) with automatic desktop app discovery and icon resolution.
  - **Controls & Now Playing**: Volume, microphone mute, monitor brightness (DDC/CI / sysfs / WMI), quick action tiles, and live media transport with album art.
- **Configurable Themes & Live Preview**:
  - 8 built-in presets (**Crimson Deck**, **Cyber Cyan**, **Emerald Matrix**, **Amber Forge**, **Violet Pulse**, **Midnight Blue**, **Monochrome Pro**, **Daylight Clean**).
  - 4 style variants (**Obsidian Glass**, **Flat Minimal**, **Tactile Keycaps**, **Neon Outline**), custom color pickers, corner roundness, column count (`4`–`6`), and glow toggle with an interactive live phone preview.
- **Fast Native Rust Host & Configurator**:
  - Single ~7 MB standalone binary (`phone-deck`) embedding both the deck server (`:8765`), localhost configurator (`:8766`), pure-Rust QR generator, font, and universal signed kiosk APK.
- **One-Command PC + Phone Setup (`phone-deck setup`)**:
  - Installs & starts the PC background host service (`systemd --user` on Linux, Startup shortcut on Windows, `LaunchAgent` on macOS).
  - Installs the **Phone Deck Config** app shortcut on your PC.
  - Strictly validates Android kiosk prerequisites, injects the universal secret-free `deck.apk`, locks Device Owner kiosk mode, configures landscape/immersive display, and pairs directly over USB ADB.
- **Cross-Platform**: Supports **Linux**, **Windows**, and **macOS**.

---

## Screenshots

| System Stats | Controls & Spotify |
| :---: | :---: |
| ![System Stats](docs/screenshots/stats.png) | ![Controls & Spotify](docs/screenshots/controls-spotify.png) |

| Cyber Cyan (Neon Outline) | Amber Forge (Tactile Keycaps) |
| :---: | :---: |
| ![Cyber Cyan Theme](docs/screenshots/theme-cyan.png) | ![Amber Forge Theme](docs/screenshots/theme-amber.png) |

### PC Configurator & Live Theme Editor

![Theme Editor](docs/screenshots/configurator-theme.png)

![App Configurator](docs/screenshots/configurator-apps.png)

---

## Quick Start

### 1. Download a Release Package
Download the archive for your OS from the [GitHub Releases](../../releases) page and extract `phone-deck` (or `phone-deck.exe`).

### 2. Android Phone Requirements (Strict Kiosk Mode)
To lock any Android phone as a true dedicated kiosk (no exit, no status bar, boots straight into the deck):
1. **Android 5.0 (API 21) or newer** (tested on Android 13).
2. **Zero accounts on the phone**: Factory reset the phone (or remove all Google/work accounts under *Settings → Passwords & accounts*) — Android blocks `dpm set-device-owner` if any account or secondary user profile exists.
3. **USB Debugging enabled** (*Settings → About phone → tap Build number 7 times → Developer options → USB debugging*).
4. **ADB installed on your PC**:
   - **Linux (Arch/CachyOS)**: `sudo pacman -S android-tools`
   - **Linux (Debian/Ubuntu)**: `sudo apt install adb`
   - **macOS**: `brew install android-platform-tools`
   - **Windows**: `winget install Google.PlatformTools`

### 3. Run Setup
Plug the phone into your PC over USB, accept the **Allow USB debugging** prompt on the phone, and run:

```bash
./phone-deck setup
```

On Windows PowerShell:
```powershell
.\phone-deck.exe setup
```

`phone-deck setup` will automatically:
1. Generate a pairing token and starter `buttons.json` in your OS data directory.
2. Install the **Phone Deck Config** desktop app/shortcut on your PC.
3. Install & start the background **Phone Deck** hosting service on your PC.
4. Check strict Android prerequisites (aborting with clear instructions if accounts exist), install the universal `deck.apk`, lock Device Owner kiosk mode, and push your PC pairing link straight to the phone.

> Want to configure only the PC first? Run `phone-deck setup --pc-only` (and later `phone-deck inject` when your phone is plugged in).

---

## CLI Commands

| Command | Description |
| :--- | :--- |
| `phone-deck setup` | Install PC host service + Config app, validate phone, inject kiosk APK & pair |
| `phone-deck setup --pc-only` | Install PC host service + Config app without touching a phone |
| `phone-deck inject` | Strictly check prerequisites and inject/pair the kiosk APK onto a connected phone |
| `phone-deck config` | Open the **Phone Deck Config** UI (`http://127.0.0.1:8766`) |
| `phone-deck serve` | Run the Phone Deck server (`:8765`) in the foreground |
| `phone-deck status` | Inspect config paths, server health, pair URL, and ADB detection |
| `phone-deck uninstall` | Remove background service & PC desktop shortcuts (`--purge` deletes config/token) |

---

## 3D-Printable Desk Stand (`3D Models/`)

Two-piece snap-fit landscape stand (25° recline, rear triangular kickstand, right-side USB-C cable cutout) originally sized for an AT&T U380AA and easily adaptable via the Partdown CAD sources:

- `3D Models/deck-stand-cradle.stl` / `.step` — rear tray + kickstand
- `3D Models/deck-stand-bezel.stl` / `.step` — snap-on front frame
- `3D Models/deck-stand-BOTH-parts.3mf` — combined FDM print bed layout
- `3D Models/deck-stand-assembly.step` — mated reference assembly
- `3D Models/CAD source (Partdown)/` — parametric CAD source

Print in PETG, ABS, or MJF nylon for resilient snap hooks.

---

## Building from Source

### Rust Host & CLI (`phone-deck`)
```bash
cargo test
cargo build --release
```
*(Note: If your workspace sits on a `noexec` mount, set `CARGO_TARGET_DIR="$HOME/.cache/phone-deck-target"`.)*

### Universal Android Kiosk APK (`Software/Phone Kiosk App/`)
Requires JDK 17 and Android SDK build-tools + platform (`ANDROID_SDK_ROOT=/opt/android-sdk`):
```bash
bash "Software/Phone Kiosk App/build.sh"
```
This produces `Software/Phone Kiosk App/deck.apk` with **no hardcoded IP or token** — pairing credentials are delivered securely at provisioning time or via the fallback setup view.

---

## Platform Notes

- **Linux**: Uses `evdev` (`/dev/uinput`) for Wayland & X11 shortcuts, `zbus` MPRIS for Spotify/media, `wpctl` for PipeWire audio, `ddcutil` / sysfs backlight for brightness, `systemd --user` for autostart, and `.desktop` entries for app discovery & Config launcher.
- **Windows**: Uses Win32 `SendInput` for shortcuts, Core Audio WASAPI for speaker/mic volume & mute, WMI for laptop brightness, Windows SMTC for Now Playing, Start Menu shortcuts + Win32 icon extraction for apps, and Startup `.lnk` shortcuts.
- **macOS**: Uses CoreGraphics `CGEvent` for shortcuts, AppleScript for system audio & Spotify, `.app` bundle `Info.plist` + `.icns` PNG extraction for apps, `LaunchAgents` for autostart, and `~/Applications/Phone Deck Config.app`.

---

## License

Code is released under the [MIT License](LICENSE). Bundled `FiraSansCondensed-Medium.ttf` is licensed under the SIL Open Font License 1.1 (`assets/OFL-FiraSans.txt`).
