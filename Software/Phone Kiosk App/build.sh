#!/usr/bin/env bash
# Builds and signs the universal (secret-free) PC Deck kiosk APK.
# Needs: jdk17, android-sdk-build-tools, android-platform.
set -euo pipefail
cd "$(dirname "$0")"

SDK="${ANDROID_SDK_ROOT:-/opt/android-sdk}"
BT="$(ls -d "$SDK"/build-tools/* | sort -V | tail -1)"
ANDROID_JAR="$(ls -d "$SDK"/platforms/*/android.jar | sort -V | tail -1)"
export JAVA_HOME="${JAVA_HOME:-/usr/lib/jvm/java-17-openjdk}"
PATH="$JAVA_HOME/bin:$BT:$PATH"
echo "build-tools: $BT"; echo "android.jar: $ANDROID_JAR"

rm -rf build && mkdir -p build/gen build/classes build/dex

# 1. Compile + link resources, generate R.java, produce a resources-only APK.
aapt2 compile --dir res -o build/res.zip
aapt2 link -o build/base.apk \
    -I "$ANDROID_JAR" \
    --manifest AndroidManifest.xml \
    -A assets \
    --java build/gen \
    --min-sdk-version 21 --target-sdk-version 33 \
    build/res.zip

# 2. Compile Java against android.jar.
javac -d build/classes -classpath "$ANDROID_JAR" \
    $(find src build/gen -name '*.java')

# 3. Dex.
d8 --min-api 21 --lib "$ANDROID_JAR" --output build/dex \
    $(find build/classes -name '*.class')

# 4. Add classes.dex into the APK.
python3 - build/base.apk build/dex/classes.dex <<'PY'
import sys, zipfile
apk, dex = sys.argv[1], sys.argv[2]
with zipfile.ZipFile(apk, "a", zipfile.ZIP_STORED) as z:
    z.write(dex, "classes.dex")
PY

# 5. Align and sign with a stable key kept OUTSIDE the repo.
KS="${DECK_KEYSTORE:-$HOME/.local/share/phone-deck/deck.keystore}"
if [ ! -f "$KS" ]; then
    mkdir -p "$(dirname "$KS")"
    keytool -genkeypair -keystore "$KS" -storepass android -keypass android \
        -alias deck -keyalg RSA -keysize 2048 -validity 10000 -dname "CN=PC Deck" >/dev/null 2>&1
fi
zipalign -f -p 4 build/base.apk build/aligned.apk
apksigner sign --ks "$KS" --ks-pass pass:android --key-pass pass:android \
    --ks-key-alias deck --out deck.apk build/aligned.apk
echo "BUILT: $(pwd)/deck.apk"
apksigner verify --print-certs deck.apk | head -1
