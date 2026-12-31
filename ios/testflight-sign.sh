#!/usr/bin/env bash
# Provision an ephemeral runner keychain, sign a previously built binary and verify its IPA.
set -Eeuo pipefail
umask 077

[[ "$(uname -s)" == Darwin ]] || { echo 'App Store signing requires macOS and Xcode.' >&2; exit 1; }
TOOLS="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
SOURCE="$1"
: "${RUNNER_TEMP:?}" "${VERSION:?}"
: "${IOS_TEAM_ID:?}" "${IOS_DISTRIBUTION_P12_BASE64:?}" "${IOS_DISTRIBUTION_P12_PASSWORD:?}"
: "${IOS_APP_PROFILE_BASE64:?}" "${IOS_WIDGET_PROFILE_BASE64:?}"
[[ "$IOS_TEAM_ID" =~ ^[A-Z0-9]{10}$ ]] || { echo 'Invalid iOS signing team ID.' >&2; exit 1; }

private_dir="$(mktemp -d "$RUNNER_TEMP/ios-testflight-sign.XXXXXX")"
keychain="$private_dir/nocturne.keychain-db"
cleanup() {
    if [[ -e "$keychain" ]]; then
        security delete-keychain "$keychain" >/dev/null 2>&1 || true
    fi
    rm -rf -- "$private_dir"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

printf '%s' "$IOS_DISTRIBUTION_P12_BASE64" | /usr/bin/base64 -D > "$private_dir/distribution.p12"
printf '%s' "$IOS_APP_PROFILE_BASE64" | /usr/bin/base64 -D > "$private_dir/app.mobileprovision"
printf '%s' "$IOS_WIDGET_PROFILE_BASE64" | /usr/bin/base64 -D > "$private_dir/widget.mobileprovision"
unset IOS_DISTRIBUTION_P12_BASE64 IOS_APP_PROFILE_BASE64 IOS_WIDGET_PROFILE_BASE64

keychain_password="$(openssl rand -hex 32)"
security create-keychain -p "$keychain_password" "$keychain"
security set-keychain-settings -lut 1800 "$keychain"
security unlock-keychain -p "$keychain_password" "$keychain"
security import "$private_dir/distribution.p12" -k "$keychain" -f pkcs12 \
    -P "$IOS_DISTRIBUTION_P12_PASSWORD" -T /usr/bin/codesign >/dev/null
security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$keychain_password" "$keychain" >/dev/null
unset IOS_DISTRIBUTION_P12_PASSWORD keychain_password
rm -f -- "$private_dir/distribution.p12"

# A certificate without its private key is absent from find-identity. The SHA-1 fingerprint
# selects the exact key for codesign and must match a certificate in each profile.
identity="$(security find-identity -v -p codesigning "$keychain" | \
    awk '/"Apple Distribution: / {fingerprint = $2; count++} END {if (count == 1) print fingerprint}')"
[[ "$identity" =~ ^[0-9A-F]{40}$ ]] || {
    echo 'The keychain must contain exactly one valid Apple Distribution signing identity.' >&2
    exit 1
}

app_id=io.github.antimajorana.nocturne
widget_id="$app_id.QuickNoteWidget"
security cms -D -i "$private_dir/app.mobileprovision" > "$private_dir/app.plist"
security cms -D -i "$private_dir/widget.mobileprovision" > "$private_dir/widget.plist"
python3 "$TOOLS/testflight_profile.py" "$private_dir/app.plist" "$app_id" "$IOS_TEAM_ID" "$identity"
python3 "$TOOLS/testflight_profile.py" "$private_dir/widget.plist" "$widget_id" "$IOS_TEAM_ID" "$identity"

export DIST="$RUNNER_TEMP/ios-testflight"
export IOS_CODESIGN_IDENTITY="$identity"
export IOS_CODESIGN_KEYCHAIN="$keychain"
export IOS_PROVISIONING_PROFILE="$private_dir/app.mobileprovision"
export IOS_WIDGET_PROVISIONING_PROFILE="$private_dir/widget.mobileprovision"
bash "$SOURCE/ios/build.sh" --skip-build --app-store
bash "$SOURCE/ios/test.sh" --app-store

# Check the package that will be uploaded, including its actual signatures and embedded profiles.
ipa="$DIST/nocturne-$VERSION-ios-arm64.ipa"
ditto -x -k "$ipa" "$private_dir/unpacked"
app="$private_dir/unpacked/Payload/Nocturne.app"
widget="$app/PlugIns/NocturneQuickNote.appex"
[[ -s "$app/Assets.car" ]] || { echo 'The App Store IPA is missing its compiled asset catalog.' >&2; exit 1; }

check_bundle() {
    local bundle="$1" bundle_id="$2" profile="$3"
    local plist="$bundle/Info.plist"
    [[ "$(/usr/libexec/PlistBuddy -c 'Print CFBundleIdentifier' "$plist")" == "$bundle_id" ]]
    [[ "$(/usr/libexec/PlistBuddy -c 'Print CFBundleShortVersionString' "$plist")" == "$VERSION" ]]
    [[ "$(/usr/libexec/PlistBuddy -c 'Print CFBundleVersion' "$plist")" == "$build_number" ]]
    [[ "$(/usr/libexec/PlistBuddy -c 'Print CFBundleSupportedPlatforms:0' "$plist")" == iPhoneOS ]]
    cmp -s "$private_dir/$profile.mobileprovision" "$bundle/embedded.mobileprovision"
    codesign --verify --strict "$bundle"
    codesign -dvv "$bundle" 2> "$private_dir/signature"
    grep -q '^Authority=Apple Distribution: ' "$private_dir/signature"
    grep -Fxq "TeamIdentifier=$IOS_TEAM_ID" "$private_dir/signature"
    codesign -d --entitlements - "$bundle" > "$private_dir/signed-entitlements.plist"
    python3 - "$private_dir/$profile.plist" "$private_dir/signed-entitlements.plist" <<'PYENTITLEMENTS'
import plistlib
import sys
from pathlib import Path

profile = plistlib.loads(Path(sys.argv[1]).read_bytes())["Entitlements"]
signed = plistlib.loads(Path(sys.argv[2]).read_bytes())
for key in (
    "application-identifier",
    "com.apple.developer.team-identifier",
    "beta-reports-active",
    "get-task-allow",
):
    if signed.get(key, False) != profile.get(key, False):
        sys.exit(f"Signed entitlement {key} disagrees with the embedded provisioning profile.")
PYENTITLEMENTS
}
IFS=. read -r major minor patch <<< "$VERSION"
build_number=$((10#$major * 1000000 + 10#$minor * 1000 + 10#$patch))
check_bundle "$app" "$app_id" app
check_bundle "$widget" "$widget_id" widget
lipo -verify_arch arm64 "$widget/NocturneQuickNote"
echo "App Store distribution signatures and provisioning verified for $app_id and $widget_id."
