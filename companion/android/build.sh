#!/usr/bin/env bash
# Build from the Android SDK and a JDK without downloading plugins.
set -euo pipefail
cd "$(dirname "$0")"
sdk=${ANDROID_HOME:?set ANDROID_HOME}
tools="$sdk/build-tools/${BUILD_TOOLS:-35.0.1}"
jar="$sdk/platforms/android-35/android.jar"
out=${OUT:-"$PWD/build"}
mkdir -p "$out"
tmp=$(mktemp -d "$out/build-XXXXXX")
trap 'rm -rf -- "$tmp"' EXIT
mkdir "$tmp/classes" "$tmp/dex"
"$tools/aapt2" compile --dir res -o "$tmp/res.zip"
"$tools/aapt2" link -I "$jar" --manifest AndroidManifest.xml --java "$tmp" --version-code "${VERSION_CODE:-1}" --version-name "${VERSION_NAME:-0.1.0}" --min-sdk-version 29 --target-sdk-version 35 -o "$tmp/base.apk" "$tmp/res.zip"
javac --release 11 -Xlint:all -encoding UTF-8 -cp "$jar" -d "$tmp/classes" src/pl/aridlin/codex/*.java "$tmp/pl/aridlin/codex/R.java"
"$tools/d8" --min-api 29 --lib "$jar" --output "$tmp/dex" "$tmp/classes"/pl/aridlin/codex/*.class
(cd "$tmp/dex" && zip -q -0 ../base.apk classes.dex)
"$tools/zipalign" -f 4 "$tmp/base.apk" "$tmp/aligned.apk"
if [[ -z "${SIGNING_KEY:-}" ]];then
    SIGNING_KEY="$out/test.p12"
    export APK_PASSWORD=android
    if [[ ! -e "$SIGNING_KEY" ]];then
        keytool -genkeypair -keystore "$SIGNING_KEY" -alias local -storepass:env APK_PASSWORD -keyalg RSA -keysize 3072 -validity 3650 -dname "CN=Local Test"
    fi
fi
"$tools/apksigner" sign --ks "$SIGNING_KEY" --ks-pass env:APK_PASSWORD --out "$tmp/app.apk" "$tmp/aligned.apk"
"$tools/apksigner" verify --verbose "$tmp/app.apk"
mv "$tmp/app.apk" "$out/codex-native.apk"
