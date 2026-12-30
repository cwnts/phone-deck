#!/usr/bin/env bash
# Installs the deck app on the connected phone and locks it into kiosk mode.
# Phone must be: factory reset, NO Google account added, USB debugging on, plugged in.
set -uo pipefail
APK="$(dirname "$0")/deck.apk"
PKG=com.deck.kiosk
ADMIN="$PKG/.AdminReceiver"

step() { printf '\n\033[1m== %s\033[0m\n' "$1"; }

step "Waiting for the phone (authorize the USB-debugging prompt on it)"
adb wait-for-device
# Wait until authorized (not 'unauthorized').
for i in $(seq 1 60); do
  state=$(adb get-state 2>/dev/null)
  [ "$state" = "device" ] && break
  echo "  phone state: ${state:-none} — tap 'Allow' (and 'Always') on the phone"; sleep 2
done
adb devices -l

step "Checking no accounts (device owner needs a fresh phone)"
accts=$(adb shell dumpsys account 2>/dev/null | grep -c 'Account {')
echo "  accounts on phone: $accts"
if [ "$accts" -gt 0 ]; then
  echo "  !! Remove all accounts (Settings > Passwords & accounts) or re-reset, then rerun."
fi

step "Installing the app"
adb install -r "$APK" || { echo "install failed"; exit 1; }

step "Making it device owner (enables true kiosk lock)"
if adb shell dpm set-device-owner "$ADMIN" 2>&1 | tee /dev/stderr | grep -q Success; then
  echo "  device owner set"
else
  echo "  !! Could not set device owner (usually means an account exists or it was set before)."
  echo "     The app will still run full-screen as the launcher, just not fully locked."
fi

step "Setting it as the home screen"
adb shell cmd package set-home-activity "$PKG/.MainActivity" 2>&1 || true

step "Rebooting into the deck"
adb reboot
echo "Done. The phone should boot straight into the deck."
