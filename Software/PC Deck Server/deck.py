#!/usr/bin/env python3
"""Turns a phone into a button panel for this PC. Run it, then scan the QR code."""
import configparser
import glob
import hmac
import json
import os
import re
import secrets
import socket
import subprocess
import threading
import time
from functools import lru_cache
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlparse
import urllib.request

from evdev import UInput, ecodes

try:
    import dbus  # Spotify control over MPRIS; optional, degrades to "no player" if missing
except Exception:
    dbus = None

HERE = Path(__file__).resolve().parent
PORT = 8765
FONT = Path("/usr/share/fonts/TTF/FiraSansCondensed-Medium.ttf")
MODIFIERS = {"ctrl": "leftctrl", "shift": "leftshift", "alt": "leftalt", "super": "leftmeta"}
DATA_DIRS = [Path.home() / ".local/share"] + [
    Path(d) for d in os.environ.get("XDG_DATA_DIRS", "/usr/local/share:/usr/share").split(":") if d]
APP_THEMES = ["KanadaIcons", "hicolor", "breeze-dark", "breeze", "Papirus"]


# ---------- buttons ----------

def desktop_entry(app_id):
    for base in DATA_DIRS:
        path = base / "applications" / f"{app_id}.desktop"
        if path.is_file():
            parser = configparser.ConfigParser(interpolation=None, strict=False, delimiters=("=",))
            parser.read(path, encoding="utf-8")
            return parser["Desktop Entry"]
    return {}


def key_codes(combo):
    """'ctrl+shift+m' -> evdev key codes."""
    codes = []
    for name in combo.lower().split("+"):
        code = ecodes.ecodes.get("KEY_" + MODIFIERS.get(name, name).upper())
        if code is None:
            raise ValueError(f'buttons.json: unknown key "{name}" in "{combo}"')
        codes.append(code)
    return codes


deck_cache = {"sig": None, "result": None}
deck_lock = threading.Lock()


def load_deck():
    """Returns (deck for the phone, flat list of keys indexed by id)."""
    path = HERE / "buttons.json"
    st = path.stat()
    sig = (st.st_mtime_ns, st.st_size)
    with deck_lock:
        if deck_cache["sig"] == sig and deck_cache["result"] is not None:
            return deck_cache["result"]
        try:
            deck = json.loads(path.read_text(encoding="utf-8"))
        except json.JSONDecodeError as err:
            raise ValueError(f"buttons.json, line {err.lineno}: {err.msg}") from err
        keys = []
        for themes, section in [*((APP_THEMES, page) for page in deck["pages"].values()),
                                (["breeze"], deck["media"]), (["breeze-dark"], deck["macros"])]:
            for key in section:
                key_themes = APP_THEMES if "app" in key else themes
                if "app" in key:
                    entry = desktop_entry(key["app"])
                    key.setdefault("label", entry.get("Name", key["app"]))
                    key.setdefault("icon", entry.get("Icon", ""))
                elif "keys" in key:
                    key["keys"] = [key["keys"]] if isinstance(key["keys"], str) else key["keys"]
                    for combo in key["keys"]:
                        key_codes(combo)
                elif "run" not in key:
                    raise ValueError(f'buttons.json: {key} needs "app", "keys" or "run"')
                key["id"] = len(keys)
                keys.append({**key, "themes": key_themes})
        deck["rev"] = str(st.st_mtime_ns)
        result = (deck, keys)
        deck_cache.update(sig=sig, result=result)
        return result


@lru_cache(maxsize=None)
def icon_file(name, themes):
    if name.startswith("/"):
        return Path(name)
    pattern = glob.escape(name) + ".*"
    for theme in themes:
        found = [p for base in DATA_DIRS for p in (base / "icons" / theme).glob(f"*/*/{pattern}")
                 if p.suffix in (".svg", ".png")]
        if found:
            size = lambda p: max([int(n) for n in re.findall(r"/(\d+)", str(p.parent))] or [512])
            return max(found, key=lambda p: (p.suffix == ".svg", size(p)))
    return next((p for p in Path("/usr/share/pixmaps").glob(pattern) if p.suffix in (".svg", ".png")), None)


press_lock = threading.Lock()


def press(key, keyboard):
    if "keys" in key:
        with press_lock:
            for combo in key["keys"]:
                codes = key_codes(combo)
                for down in (1, 0):
                    for code in codes if down else reversed(codes):
                        keyboard.write(ecodes.EV_KEY, code, down)
                    keyboard.syn()
                    time.sleep(0.03)
        return
    if "app" in key:
        if not desktop_entry(key["app"]):
            raise ValueError(f'{key["label"]} isn\'t installed on the PC any more')
        command = ["kstart", "--application", key["app"]]
    else:
        command = key["run"]
    subprocess.Popen(command, start_new_session=True, stdin=subprocess.DEVNULL,
                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


# ---------- stats ----------

def output(*command, timeout=3):
    try:
        return subprocess.run(command, capture_output=True, text=True, timeout=timeout).stdout
    except (OSError, subprocess.TimeoutExpired):
        return ""


def cpu_temp():
    for name in Path("/sys/class/hwmon").glob("*/name"):
        if name.read_text().strip() in ("k10temp", "coretemp"):
            return int((name.parent / "temp1_input").read_text()) / 1000


def gpu():
    fields = "utilization.gpu,temperature.gpu,memory.used,memory.total"
    try:
        load, temp, used, total = map(float, output(
            "nvidia-smi", f"--query-gpu={fields}", "--format=csv,noheader,nounits").split("\n")[0].split(","))
    except ValueError:
        return None
    return {"load": load, "temp": temp, "used": used / 1024, "total": total / 1024}


def net_bytes(name):
    return sum(int(p.read_text()) for p in Path("/sys/class/net").glob(f"*/statistics/{name}")
               if (p.parent.parent / "device").exists())


# Zeros make the first reading an average since boot, which is a fair starting value.
last = {"at": 0, "busy": 0, "total": 0, "rx": 0, "tx": 0, "stats": None}
stats_lock = threading.Lock()


def stats():
    with stats_lock:
        now = time.monotonic()
        if last["stats"] and now - last["at"] < 1:
            return last["stats"]
        ticks = [int(n) for n in Path("/proc/stat").read_text().split("\n")[0].split()[1:9]]
        total, busy = sum(ticks), sum(ticks) - ticks[3] - ticks[4]
        rx, tx = net_bytes("rx_bytes"), net_bytes("tx_bytes")
        mem = {k: int(v.split()[0]) / 1024**2 for k, v in
               (line.split(":") for line in Path("/proc/meminfo").read_text().splitlines())}
        elapsed = now - last["at"]
        result = {
            "cpu": {"load": 100 * (busy - last["busy"]) / max(1, total - last["total"]), "temp": cpu_temp()},
            "gpu": gpu(),
            "mem": {"used": mem["MemTotal"] - mem["MemAvailable"], "total": mem["MemTotal"]},
            "net": {"down": max(0, rx - last["rx"]) / elapsed, "up": max(0, tx - last["tx"]) / elapsed},
            "mic_muted": "MUTED" in output("wpctl", "get-volume", "@DEFAULT_AUDIO_SOURCE@"),
            "sound_muted": "MUTED" in output("wpctl", "get-volume", "@DEFAULT_AUDIO_SINK@"),
        }
        last.update(at=now, busy=busy, total=total, rx=rx, tx=tx, stats=result)
        return result


# ---------- system controls (volume, mic, brightness) ----------

def wpctl_sink():
    out = output("wpctl", "get-volume", "@DEFAULT_AUDIO_SINK@")
    match = re.search(r"[\d.]+", out)
    return {"volume": min(100, round(float(match.group()) * 100)) if match else 0, "muted": "MUTED" in out}


# Monitor brightness over DDC/CI is slow (~1 s) and has no event, so cache and refresh off-thread.
bright = {"value": None, "at": 0.0, "refreshing": False, "target": None, "writing": False}
bright_lock = threading.Lock()


def _brightness_refresh():
    try:
        match = re.search(r"current value =\s*(\d+)", output("ddcutil", "getvcp", "10", timeout=6))
        with bright_lock:
            # Don't clobber a pending/recent user write with an older read.
            if bright["target"] is None and not bright["writing"]:
                bright["value"] = int(match.group(1)) if match else None
            bright["at"] = time.monotonic()
    finally:
        with bright_lock:
            bright["refreshing"] = False


def brightness_get():
    now = time.monotonic()
    with bright_lock:
        if not bright["refreshing"] and not bright["writing"] and (
            bright["at"] == 0.0 or now - bright["at"] >= 30
        ):
            bright["refreshing"] = True
            threading.Thread(target=_brightness_refresh, daemon=True).start()
        return bright["value"]


def _brightness_writer():
    while True:
        with bright_lock:
            val = bright["target"]
            if val is None:
                bright["writing"] = False
                return
            bright["target"] = None
        output("ddcutil", "setvcp", "10", str(val), timeout=10)


def brightness_set(value):
    value = max(0, min(100, int(value)))
    with bright_lock:
        bright.update(value=value, at=time.monotonic(), target=value)
        if not bright["writing"]:
            bright["writing"] = True
            threading.Thread(target=_brightness_writer, daemon=True).start()


def system_state():
    sink = wpctl_sink()
    return {"volume": sink["volume"], "sound_muted": sink["muted"],
            "mic_muted": "MUTED" in output("wpctl", "get-volume", "@DEFAULT_AUDIO_SOURCE@"),
            "brightness": brightness_get()}


def set_control(what, value):
    if what == "volume":
        output("wpctl", "set-volume", "@DEFAULT_AUDIO_SINK@", f"{max(0, min(100, int(value)))}%")
    elif what == "brightness":
        brightness_set(value)
    elif what == "sound":
        output("wpctl", "set-mute", "@DEFAULT_AUDIO_SINK@", "toggle")
    elif what == "mic":
        output("wpctl", "set-mute", "@DEFAULT_AUDIO_SOURCE@", "toggle")
    else:
        raise ValueError(f"unknown control {what!r}")


landscape_lock = threading.Lock()


def ensure_phone_landscape():
    """Re-applies landscape lock over ADB after a phone reboot (Android resets user_rotation to 0 on boot)."""
    if not landscape_lock.acquire(blocking=False):
        return
    try:
        for _ in range(5):
            if output("adb", "get-state", timeout=3).strip() == "device":
                rot_auto = output("adb", "shell", "settings", "get", "system", "accelerometer_rotation", timeout=3).strip()
                rot_user = output("adb", "shell", "settings", "get", "system", "user_rotation", timeout=3).strip()
                if rot_auto == "0" and rot_user != "1":
                    output("adb", "shell", "wm", "fixed-to-user-rotation", "enabled", timeout=4)
                    output("adb", "shell", "wm", "user-rotation", "lock", "1", timeout=4)
                return
            time.sleep(2)
    finally:
        landscape_lock.release()


# ---------- Spotify (MPRIS over D-Bus) ----------

SPOTIFY, MPRIS, PLAYER = "org.mpris.MediaPlayer2.spotify", "/org/mpris/MediaPlayer2", "org.mpris.MediaPlayer2.Player"
dbus_lock = threading.Lock()  # dbus-python shares one connection; serialize the worker threads
bus = [None]
art = {"url": None, "data": b"", "ctype": "image/jpeg"}


def spotify_obj():
    if bus[0] is None:
        bus[0] = dbus.SessionBus()
    return bus[0].get_object(SPOTIFY, MPRIS)


def spotify_props():
    return dbus.Interface(spotify_obj(), "org.freedesktop.DBus.Properties")


def spotify_state():
    if not dbus:
        return {"running": False}
    with dbus_lock:
        try:
            props = spotify_props()
            status = str(props.Get(PLAYER, "PlaybackStatus"))
            meta = props.Get(PLAYER, "Metadata")
            position = int(props.Get(PLAYER, "Position"))
        except Exception:
            return {"running": False}
    return {"running": True, "playing": status == "Playing",
            "title": str(meta.get("xesam:title", "")),
            "artist": ", ".join(str(a) for a in (meta.get("xesam:artist") or [])),
            "length": int(meta.get("mpris:length", 0) or 0), "position": position,
            "art": bool(meta.get("mpris:artUrl", ""))}


def spotify_do(action):
    method = {"playpause": "PlayPause", "next": "Next", "prev": "Previous"}.get(action)
    if not method:
        raise ValueError(f"unknown action {action!r}")
    if not dbus:
        return
    with dbus_lock:
        try:
            getattr(dbus.Interface(spotify_obj(), PLAYER), method)()
        except Exception:
            pass


def spotify_art():
    if not dbus:
        return None
    with dbus_lock:
        try:
            url = str(spotify_props().Get(PLAYER, "Metadata").get("mpris:artUrl", ""))
        except Exception:
            return None
    if not url:
        return None
    if art["url"] != url:
        try:
            if url.startswith("file://"):
                data = Path(urllib.parse.unquote(urlparse(url).path)).read_bytes()
            else:
                with urllib.request.urlopen(url, timeout=5) as response:
                    data = response.read()
        except (OSError, ValueError):
            return None
        art.update(url=url, data=data, ctype="image/png" if url.endswith(".png") else "image/jpeg")
    return art["data"], art["ctype"]


# ---------- web server ----------

def load_token():
    path = HERE / ".token"
    if not path.exists():
        with open(os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "w") as file:
            file.write(secrets.token_urlsafe(24))
    return path.read_text().strip()


class Handler(BaseHTTPRequestHandler):
    token = keyboard = None
    timeout = 10

    def log_message(self, *args):
        pass  # request lines contain the pairing token

    def reply(self, code, body, ctype="application/json", headers=()):
        if ctype == "application/json":
            body = json.dumps(body)
        body = body.encode() if isinstance(body, str) else body
        self.send_response(code)
        for name, value in (("Content-Type", ctype), ("Content-Length", str(len(body))), *headers):
            self.send_header(name, value)
        self.end_headers()
        self.wfile.write(body)

    def is_token(self, value):
        return hmac.compare_digest(value.encode(), self.token.encode())

    def paired(self):
        cookies = self.headers.get("Cookie", "").split(";")
        return any(self.is_token(c.strip()[5:]) for c in cookies if c.strip().startswith("deck="))

    def handle_safely(self, route):
        try:
            route(urlparse(self.path))
        except (BrokenPipeError, ConnectionResetError, TimeoutError):
            pass
        except (ValueError, KeyError, IndexError, TypeError, OSError) as err:
            self.reply(400, {"error": str(err)})

    def do_GET(self):
        self.handle_safely(self.get)

    def do_POST(self):
        self.handle_safely(self.post)

    def get(self, url):
        week = [("Cache-Control", "private, max-age=604800")]
        cookie = ("Set-Cookie", f"deck={self.token}; Path=/; Max-Age=31536000; HttpOnly; SameSite=Lax")
        if url.path == "/pair":
            if not self.is_token(parse_qs(url.query).get("t", [""])[0]):
                return self.reply(403, "This link is out of date. Scan the QR code on the PC again.", "text/plain")
            if self.client_address[0] != "127.0.0.1":
                threading.Thread(target=ensure_phone_landscape, daemon=True).start()
            fresh = (HERE / "index.html").stat().st_mtime_ns  # bust the WebView cache when the UI changes
            return self.reply(303, "", "text/plain", [("Location", f"/?v={fresh}"), cookie])
        if url.path == "/":
            return self.reply(200, (HERE / "index.html").read_bytes(), "text/html; charset=utf-8",
                              [("Cache-Control", "no-store"), *([cookie] if self.paired() else [])])
        if url.path == "/font":
            return self.reply(200, FONT.read_bytes(), "font/ttf", week)
        if not self.paired():
            return self.reply(401, {"error": "Not paired"})
        no_store = [("Cache-Control", "no-store")]
        if url.path == "/deck":
            if self.client_address[0] != "127.0.0.1":
                threading.Thread(target=ensure_phone_landscape, daemon=True).start()
            return self.reply(200, load_deck()[0], headers=no_store)
        if url.path == "/rev":
            return self.reply(200, {"rev": str((HERE / "buttons.json").stat().st_mtime_ns)}, headers=no_store)
        if url.path == "/stats":
            return self.reply(200, {**stats(), "rev": str((HERE / "buttons.json").stat().st_mtime_ns)}, headers=no_store)
        if url.path == "/system":
            return self.reply(200, {**system_state(), "rev": str((HERE / "buttons.json").stat().st_mtime_ns)}, headers=no_store)
        if url.path == "/spotify":
            return self.reply(200, spotify_state(), headers=no_store)
        if url.path == "/spotify/art":
            got = spotify_art()
            if got:
                return self.reply(200, got[0], got[1], week)
            return self.reply(404, {"error": "No art"})
        if url.path.startswith("/icon/"):
            key = load_deck()[1][int(url.path[6:])]
            path = icon_file(key.get("icon", ""), tuple(key["themes"])) if key.get("icon") else None
            if path:
                ctype = "image/svg+xml" if path.suffix == ".svg" else "image/png"
                return self.reply(200, path.read_bytes(), ctype, week)
        self.reply(404, {"error": "Not found"})

    def post(self, url):
        if not self.paired():
            return self.reply(401, {"error": "Not paired"})
        length = min(int(self.headers.get("Content-Length", 0)), 1000)
        request = json.loads(self.rfile.read(length)) if length else {}
        if url.path == "/press":
            deck, keys = load_deck()
            if request["rev"] != deck["rev"]:  # ids may have shifted since the phone loaded them
                return self.reply(409, {"error": "The buttons changed. Reloading."})
            if request["id"] not in range(len(keys)):
                raise ValueError("No such button")
            press(keys[request["id"]], self.keyboard)
            return self.reply(200, {})
        if url.path == "/system":
            set_control(request["set"], request.get("value"))
            return self.reply(200, system_state())
        if url.path == "/spotify":
            spotify_do(request["do"])
            return self.reply(200, {})
        self.reply(404, {"error": "Not found"})


def lan_ip():
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe:
        probe.connect(("192.0.2.1", 9))  # picks the outgoing interface; UDP connect sends nothing
        return probe.getsockname()[0]


def main():
    load_deck()  # fail now, with a readable message, if buttons.json is broken
    Handler.token = load_token()
    keyboard_keys = [c for c in ecodes.keys if 0 < c < 0x100]  # above this are mouse and gamepad buttons
    Handler.keyboard = UInput({ecodes.EV_KEY: keyboard_keys}, name="Phone deck")
    threading.Thread(target=brightness_get, daemon=True).start()  # warm the slow DDC/CI read
    threading.Thread(target=ensure_phone_landscape, daemon=True).start()
    server = ThreadingHTTPServer(("", PORT), Handler)
    link = f"http://{lan_ip()}:{PORT}/pair?t={Handler.token}"
    try:
        subprocess.run(["qrencode", "-t", "ANSIUTF8", link])
    except FileNotFoundError:
        pass
    print(f"Scan this with the phone, or open:\n{link}\n\nAnyone with this link can press the buttons, so "
          "keep it private.\nPress Ctrl+C to stop.", flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
