#!/usr/bin/env bash
# Bind release builds to the first permanent signing certificate.
set -euo pipefail
: "${ANDROID_SIGNING_SHA256:?Missing pinned Android certificate SHA-256}"
expected="$(printf '%s' "$ANDROID_SIGNING_SHA256" | tr -d ':' | tr '[:upper:]' '[:lower:]')"
[[ "$expected" =~ ^[0-9a-f]{64}$ ]] || { echo 'Invalid pinned certificate SHA-256.' >&2; exit 1; }
sdk="${ANDROID_SDK_ROOT:-${ANDROID_HOME:?}}"
signer="$sdk/build-tools/${NOCTURNE_BUILD_TOOLS_VERSION:-35.0.0}/apksigner"
actual="$("$signer" verify --print-certs "$1" | sed -n 's/^Signer #1 certificate SHA-256 digest: //p')"
[[ "$actual" == "$expected" ]] || { echo 'Android signing identity changed. Release stopped.' >&2; exit 1; }
echo 'Verified the pinned Android release identity.'
