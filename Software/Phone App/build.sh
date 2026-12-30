#!/usr/bin/env bash
# Builds and signs the standard (non-kiosk) Phone Deck Android APK.
set -euo pipefail
cd "$(dirname "$0")"

SDK="${ANDROID_SDK_ROOT:-/opt/android-sdk}"
BT="$(ls -d "$SDK"/build-tools/* | sort -V | tail -1)"
ANDROID_JAR="$(ls -d "$SDK"/platforms/*/android.jar | sort -V | tail -1)"
export JAVA_HOME="${JAVA_HOME:-/usr/lib/jvm/java-17-openjdk}"
PATH="$JAVA_HOME/bin:$BT:$PATH"

rm -rf build && mkdir -p build/gen build/classes build/dex

aapt2 compile --dir res -o build/res.zip
aapt2 link -o build/base.apk \
    -I "$ANDROID_JAR" \
    --manifest AndroidManifest.xml \
    -A assets \
    --java build/gen \
    --min-sdk-version 21 --target-sdk-version 33 \
    build/res.zip

javac -d build/classes -classpath "$ANDROID_JAR" \
    $(find src build/gen -name '*.java')

d8 --min-api 21 --lib "$ANDROID_JAR" --output build/dex \
    $(find build/classes -name '*.class')

python3 - build/base.apk build/dex/classes.dex <<'PY'
import sys, zipfile
apk, dex = sys.argv[1], sys.argv[2]
with zipfile.ZipFile(apk, "a", zipfile.ZIP_STORED) as z:
    z.write(dex, "classes.dex")
PY

KS="${DECK_KEYSTORE:-$HOME/.local/share/phone-deck/deck.keystore}"
if [ ! -f "$KS" ]; then
    mkdir -p "$(dirname "$KS")"
    keytool -genkeypair -keystore "$KS" -storepass android -keypass android \
        -alias deck -keyalg RSA -keysize 2048 -validity 10000 -dname "CN=PC Deck" >/dev/null 2>&1
fi
zipalign -f -p 4 build/base.apk build/aligned.apk
apksigner sign --ks "$KS" --ks-pass pass:android --key-pass pass:android \
    --ks-key-alias deck --out phone-deck-app.apk build/aligned.apk
rm -rf build
echo "BUILT: $(pwd)/phone-deck-app.apk"
apksigner verify --print-certs phone-deck-app.apk | head -1
