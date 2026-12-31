#!/usr/bin/env bash
# Run only on a fresh macOS Actions runner. A partially configured identity is
# a release failure, never an invitation to silently downgrade the package.
set -euo pipefail
: "${RUNNER_TEMP:?}" "${GITHUB_OUTPUT:?}"
cd "$(dirname "$0")/../.."
if [[ -z "${APPLE_CERTIFICATE_BASE64:-}${APPLE_CERTIFICATE_PASSWORD:-}${APPLE_SIGNING_IDENTITY:-}${APPLE_ID:-}${APPLE_TEAM_ID:-}${APPLE_APP_PASSWORD:-}" ]]; then
    bash packaging/OSX/package.sh "$@"
    echo 'signing=ad-hoc' >>"$GITHUB_OUTPUT"
    exit
fi
: "${APPLE_CERTIFICATE_BASE64:?}" "${APPLE_CERTIFICATE_PASSWORD:?}" "${APPLE_SIGNING_IDENTITY:?}"
: "${APPLE_ID:?}" "${APPLE_TEAM_ID:?}" "${APPLE_APP_PASSWORD:?}"
[[ "$APPLE_SIGNING_IDENTITY" == "Developer ID Application: "* ]] || {
    echo 'Expected a Developer ID Application identity.' >&2
    exit 1
}
umask 077
dir="$(mktemp -d "$RUNNER_TEMP/nocturne-sign.XXXXXXXX")"
keychain="$dir/build.keychain-db"
pass="$(openssl rand -hex 32)"
previous="$(security default-keychain -d user | sed -E 's/^[[:space:]]*"([^"]+)".*$/\1/')"
cleanup() {
    security list-keychains -d user -s "$previous" || true
    security delete-keychain "$keychain" || true
    rm -f "$dir/identity.p12"
}
trap cleanup EXIT
printf '%s' "$APPLE_CERTIFICATE_BASE64" | base64 -D > "$dir/identity.p12"
security create-keychain -p "$pass" "$keychain"
security set-keychain-settings -lut 7200 "$keychain"
security unlock-keychain -p "$pass" "$keychain"
security import "$dir/identity.p12" -k "$keychain" -P "$APPLE_CERTIFICATE_PASSWORD" -T /usr/bin/codesign
rm -f "$dir/identity.p12"
unset APPLE_CERTIFICATE_BASE64 APPLE_CERTIFICATE_PASSWORD
security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$pass" "$keychain" >/dev/null
security list-keychains -d user -s "$keychain" "$previous"
security find-identity -v -p codesigning "$keychain" | grep -Fq -- "$APPLE_SIGNING_IDENTITY"
bash packaging/OSX/package.sh "$@"
for image in dist/macos/*.dmg; do
    xcrun stapler validate "$image"
    spctl --assess --type open --context context:primary-signature "$image"
done
echo 'signing=Developer ID and notarization' >>"$GITHUB_OUTPUT"
