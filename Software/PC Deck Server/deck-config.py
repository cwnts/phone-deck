#!/usr/bin/env python3
"""Desktop configurator for the Phone Deck.

Runs a localhost-only web UI (opened in a Chrome app window) to edit which apps
and games show on the deck and to change deck/phone settings. Edits
~/.local/share/phone-deck/buttons.json, which deck.py reloads within ~2s.
"""
import configparser
import glob
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlparse
import urllib.request

DECK_DIR = Path.home() / ".local/share/phone-deck"
BUTTONS = DECK_DIR / "buttons.json"
TOKEN_FILE = DECK_DIR / ".token"
HERE = Path(__file__).resolve().parent
DECK_PORT = 8765
CONFIG_PORT = 8766
SERVICE = "phone-deck.service"
DATA_DIRS = [Path.home() / ".local/share"] + [
    Path(d) for d in os.environ.get("XDG_DATA_DIRS", "/usr/local/share:/usr/share").split(":") if d]
APP_THEMES = ["KanadaIcons", "hicolor", "breeze-dark", "breeze", "Papirus"]

try:
    from evdev import ecodes
    _MODS = {"ctrl": "leftctrl", "shift": "leftshift", "alt": "leftalt", "super": "leftmeta"}

    def bad_key(combo):
        """Returns the first unknown key in a combo (or list of combos), else None."""
        for one in (combo if isinstance(combo, list) else [combo]):
            for name in str(one).lower().split("+"):
                if ecodes.ecodes.get("KEY_" + _MODS.get(name, name).upper()) is None:
                    return one
        return None
except Exception:
    def bad_key(combo):
        return None


# ---------- desktop entries + icons (mirrors deck.py) ----------

def desktop_apps():
    """Every installed, visible application the deck could launch."""
    seen = {}
    for base in DATA_DIRS:
        for path in sorted((base / "applications").glob("*.desktop")):
            if path.stem in seen:
                continue
            try:
                parser = configparser.ConfigParser(interpolation=None, strict=False, delimiters=("=",))
                parser.read(path, encoding="utf-8")
                entry = parser["Desktop Entry"]
            except (configparser.Error, KeyError, OSError):
                continue
            if entry.get("Type", "Application") != "Application":
                continue
            if entry.get("NoDisplay", "").lower() == "true" or entry.get("Hidden", "").lower() == "true":
                continue
            seen[path.stem] = {"id": path.stem, "name": entry.get("Name", path.stem),
                               "icon": entry.get("Icon", "")}
    return sorted(seen.values(), key=lambda a: a["name"].lower())


def icon_path(name):
    if not name:
        return None
    if name.startswith("/"):
        path = Path(name)
        return path if path.is_file() else None
    pattern = glob.escape(name) + ".*"
    for theme in APP_THEMES:
        found = [p for base in DATA_DIRS for p in (base / "icons" / theme).glob(f"*/*/{pattern}")
                 if p.suffix in (".svg", ".png")]
        if found:
            size = lambda p: max([int(n) for n in re.findall(r"/(\d+)", str(p.parent))] or [512])
            return max(found, key=lambda p: (p.suffix == ".svg", size(p)))
    return next((p for p in Path("/usr/share/pixmaps").glob(pattern) if p.suffix in (".svg", ".png")), None)


# ---------- config read/write ----------

def read_config():
    return json.loads(BUTTONS.read_text(encoding="utf-8"))


def write_config(data):
    if not isinstance(data, dict) or not isinstance(data.get("pages"), dict):
        raise ValueError("config must have a 'pages' object")
    for page, items in data["pages"].items():
        if not isinstance(items, list):
            raise ValueError(f"page {page!r} must be a list")
        for item in items:
            if not isinstance(item, dict) or not ({"app", "keys", "run"} & set(item)):
                raise ValueError(f"every button needs app, keys or run: {item!r}")
            if "keys" in item:
                unknown = bad_key(item["keys"])
                if unknown:
                    raise ValueError(f"unknown key in shortcut: {unknown!r}")
    tmp = BUTTONS.with_name(BUTTONS.name + ".tmp")
    tmp.write_text(json.dumps(data, indent=2, ensure_ascii=False), encoding="utf-8")
    os.replace(tmp, BUTTONS)


# ---------- deck + phone status ----------

def lan_ip():
    try:
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe:
            probe.connect(("192.0.2.1", 9))
            return probe.getsockname()[0]
    except OSError:
        return "127.0.0.1"


def token():
    return TOKEN_FILE.read_text(encoding="utf-8").strip() if TOKEN_FILE.exists() else ""


def pair_url():
    return f"http://{lan_ip()}:{DECK_PORT}/pair?t={token()}"


def service_active():
    return subprocess.run(["systemctl", "--user", "is-active", SERVICE],
                          capture_output=True, text=True).stdout.strip() == "active"


def adb(*args, timeout=8):
    try:
        return subprocess.run(["adb", *args], capture_output=True, text=True, timeout=timeout)
    except (OSError, subprocess.TimeoutExpired):
        return None


def phone_state():
    got = adb("get-state")
    connected = bool(got and got.stdout.strip() == "device")
    state = {"connected": connected}
    if connected:
        def setting(ns, key):
            res = adb("shell", "settings", "get", ns, key)
            return res.stdout.strip() if res else ""
        state["landscape_locked"] = setting("system", "accelerometer_rotation") == "0"
        state["brightness_full"] = (setting("system", "screen_brightness_mode") == "0"
                                    and setting("system", "screen_brightness") == "255")
        state["bars_hidden"] = "immersive" in setting("global", "policy_control")
    return state


def do_action(body):
    what = body.get("do")
    on = bool(body.get("on"))
    if what == "restart":
        subprocess.run(["systemctl", "--user", "restart", SERVICE])
        return {"ok": True, "service_active": service_active()}
    if what == "reload_phone":
        BUTTONS.touch()  # bump rev so the phone reloads the UI
        return {"ok": True}
    if what == "reboot_phone":
        adb("reboot")
        return {"ok": True}
    if what == "landscape":
        if on:
            adb("shell", "wm", "fixed-to-user-rotation", "enabled")
            adb("shell", "wm", "user-rotation", "lock", "1")
        else:
            adb("shell", "wm", "fixed-to-user-rotation", "default")
            adb("shell", "wm", "user-rotation", "free")
        return {"ok": True, "phone": phone_state()}
    if what == "brightness":
        adb("shell", "settings", "put", "system", "screen_brightness_mode", "0" if on else "1")
        if on:
            adb("shell", "settings", "put", "system", "screen_brightness", "255")
        return {"ok": True, "phone": phone_state()}
    if what == "bars":
        if on:
            adb("shell", "settings", "put", "global", "policy_control", "immersive.full=*")
        else:
            adb("shell", "settings", "delete", "global", "policy_control")
        return {"ok": True, "phone": phone_state()}
    raise ValueError(f"unknown action {what!r}")


# ---------- web server (localhost only) ----------

class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def send(self, code, body, ctype="application/json"):
        if ctype == "application/json":
            body = json.dumps(body).encode()
        elif isinstance(body, str):
            body = body.encode()
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        url = urlparse(self.path)
        query = parse_qs(url.query)
        try:
            if url.path == "/":
                return self.send(200, (HERE / "config.html").read_text(encoding="utf-8"),
                                 "text/html; charset=utf-8")
            if url.path == "/api/config":
                return self.send(200, read_config())
            if url.path == "/api/apps":
                return self.send(200, desktop_apps())
            if url.path == "/api/info":
                return self.send(200, {"ip": lan_ip(), "port": DECK_PORT, "pair_url": pair_url(),
                                       "service_active": service_active(), "phone": phone_state()})
            if url.path == "/api/icon":
                path = icon_path(query.get("app", query.get("name", [""]))[0])
                if path:
                    ctype = ("image/svg+xml" if path.suffix == ".svg"
                             else "image/jpeg" if path.suffix in (".jpg", ".jpeg") else "image/png")
                    return self.send(200, path.read_bytes(), ctype)
                return self.send(404, {"error": "no icon"})
            if url.path == "/api/qr":
                result = subprocess.run(["qrencode", "-o", "-", "-t", "PNG", "-s", "6", "-m", "2", pair_url()],
                                        capture_output=True)
                return self.send(200, result.stdout, "image/png")
            self.send(404, {"error": "not found"})
        except (OSError, ValueError, KeyError) as err:
            self.send(500, {"error": str(err)})

    def do_POST(self):
        url = urlparse(self.path)
        length = int(self.headers.get("Content-Length", 0))
        try:
            body = json.loads(self.rfile.read(length)) if length else {}
            if url.path == "/api/config":
                write_config(body)
                return self.send(200, {"ok": True})
            if url.path == "/api/action":
                return self.send(200, do_action(body))
            self.send(404, {"error": "not found"})
        except (OSError, ValueError, KeyError) as err:
            self.send(400, {"error": str(err)})


class LocalServer(ThreadingHTTPServer):
    allow_reuse_address = True


def config_already_running(port):
    try:
        with urllib.request.urlopen(f"http://127.0.0.1:{port}/api/config", timeout=1) as r:
            return r.status == 200 and "pages" in json.loads(r.read())
    except Exception:
        return False


def main():
    if not BUTTONS.exists():
        sys.exit(f"No deck config at {BUTTONS} — is the phone deck installed?")
    server = None
    try:
        server = LocalServer(("127.0.0.1", CONFIG_PORT), Handler)
        port = CONFIG_PORT
    except OSError:
        if config_already_running(CONFIG_PORT):
            port = CONFIG_PORT
        else:
            server = LocalServer(("127.0.0.1", 0), Handler)
            port = server.server_address[1]
    if server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
    url = f"http://127.0.0.1:{port}/"

    if "--no-browser" in sys.argv or os.environ.get("DECK_CONFIG_NOBROWSER"):
        print(url, flush=True)
        try:
            while True:
                time.sleep(3600)
        except KeyboardInterrupt:
            pass
        if server:
            server.shutdown()
        return

    chrome = next((shutil.which(b) for b in
                   ("google-chrome-stable", "google-chrome", "chromium", "brave") if shutil.which(b)), None)
    if chrome:
        profile = Path.home() / ".cache/phone-deck-config"
        subprocess.run([chrome, f"--app={url}", f"--user-data-dir={profile}",
                        "--window-size=1120,780", "--class=phone-deck-config",
                        "--no-first-run", "--no-default-browser-check",
                        "--disable-background-mode"])
    else:
        import webbrowser
        webbrowser.open(url)
        print(f"Opened {url} — close this window to quit.", flush=True)
        try:
            input()
        except (EOFError, KeyboardInterrupt):
            pass
    if server:
        server.shutdown()


if __name__ == "__main__":
    main()
