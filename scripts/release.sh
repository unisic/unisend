#!/bin/bash
# Builds a signed release APK and the update.json that announces it, signed with minisign, into
# dist/<version>/. Upload all three; the app reads update.json at UNISEND_UPDATE_URL, refuses it
# without a valid update.json.minisig beside it, and fetches the APK it names.
#
# Usage: scripts/release.sh <versionName> [notes]
#
# Environment (nothing of the key is ever kept in this repository):
#   UNISEND_KEYSTORE, UNISEND_KEYSTORE_PASSWORD, UNISEND_KEY_ALIAS, UNISEND_KEY_PASSWORD
#       The release key. Keep it and its passwords outside the repo, and keep a backup: every
#       update must be signed with the same key, or Android refuses to install it.
#   UNISEND_UPDATE_URL   https URL the app checks, baked into this build, e.g.
#       https://github.com/<owner>/<repo>/releases/latest/download/update.json
#   UNISEND_APK_BASE     https folder the APK will be served from, e.g.
#       https://github.com/<owner>/<repo>/releases/download/v<versionName>
#   UNISEND_MINISIGN_KEY  the minisign secret key whose public half is `feed::KEY` in
#       src/backend/update/feed.rs; default ~/.config/unisend/minisign.key. Keep a backup: a copy
#       signed by another key is refused by every installed app. Needs `minisign`.
#   ANDROID_NDK_HOME, cargo-ndk, and optionally KLIPY_API_KEY, as for any Android build.
#
# The version code is the commit count of HEAD, so every release must come from a newer commit.
set -euo pipefail

name=${1:?usage: scripts/release.sh <versionName> [notes]}
notes=${2:-}
for var in UNISEND_KEYSTORE UNISEND_KEYSTORE_PASSWORD UNISEND_KEY_ALIAS UNISEND_KEY_PASSWORD UNISEND_UPDATE_URL UNISEND_APK_BASE; do
    [ -n "${!var:-}" ] || { echo "$var is not set" >&2; exit 1; }
done
[ -f "$UNISEND_KEYSTORE" ] || { echo "no keystore at UNISEND_KEYSTORE" >&2; exit 1; }
minisign_key=${UNISEND_MINISIGN_KEY:-$HOME/.config/unisend/minisign.key}
[ -f "$minisign_key" ] || { echo "no minisign key at $minisign_key" >&2; exit 1; }
command -v minisign >/dev/null || { echo "minisign is not installed" >&2; exit 1; }
case "$UNISEND_UPDATE_URL$UNISEND_APK_BASE" in
    https://*https://*) ;;
    *) echo "UNISEND_UPDATE_URL and UNISEND_APK_BASE must be https" >&2; exit 1 ;;
esac

cd "$(git rev-parse --show-toplevel)"
# A build from uncommitted changes would share its version code with the next commit's.
git diff --quiet HEAD || { echo "commit or stash changes first" >&2; exit 1; }
code=$(git rev-list --count HEAD)
apk_name="Unisend-$name.apk"
out=dist/$name
mkdir -p "$out"

export UNISEND_UPDATE_URL UNISEND_VERSION_CODE=$code UNISEND_VERSION_NAME=$name
cargo ndk -t arm64-v8a -P 26 -o android/app/src/main/jniLibs build --release --lib
(cd android && ./gradlew --no-daemon -q assembleRelease)

apk=android/app/build/outputs/apk/release/app-release.apk
[ -f "$apk" ] || { echo "no signed APK at $apk" >&2; exit 1; }
cp "$apk" "$out/$apk_name"
sum=$(sha256sum "$out/$apk_name" | cut -d' ' -f1)
jq -n --argjson code "$code" --arg name "$name" --arg url "${UNISEND_APK_BASE%/}/$apk_name" --arg sha "$sum" --arg notes "$notes" \
    '{versionCode: $code, versionName: $name, url: $url, sha256: $sha, notes: $notes}' > "$out/update.json"
minisign -S -s "$minisign_key" -m "$out/update.json" -t "Unisend $name"

echo "versionCode $code, sha256 $sum"
echo "upload $out/$apk_name to ${UNISEND_APK_BASE%/}/, and $out/update.json with $out/update.json.minisig beside it to $UNISEND_UPDATE_URL"
