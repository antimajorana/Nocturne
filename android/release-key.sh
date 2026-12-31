#!/usr/bin/env bash
# Only the project maintainer runs this locally, with a private backup destination.
# Does not change GitHub or overwrite an existing identity. Password entry is
# interactive and keytool protects the private key in PKCS12 format.
set -euo pipefail
if [[ $# != 1 || "$1" != /*.p12 || -e "$1" || -L "$1" ]]; then
    echo 'Supply an unused absolute path ending in .p12 outside the checkout.' >&2
    exit 2
fi
root="$(cd "$(dirname "$0")/.." && pwd -P)"
dir="$(cd "$(dirname "$1")" && pwd -P)"
[[ "$dir/" != "$root/"* ]] || { echo 'Keep the release key outside the checkout.' >&2; exit 2; }
umask 077
keytool -genkeypair -keystore "$1" -storetype PKCS12 -alias nocturne -keyalg RSA -keysize 4096 \
    -validity 10000 -dname "CN=Nocturne Android Release"
echo "Keep an encrypted offline backup of the keystore and its password."
echo "Set ANDROID_KEYSTORE_BASE64 and ANDROID_KEYSTORE_PASSWORD as repository secrets."
echo "Pin the SHA256 certificate digest shown below as the ANDROID_SIGNING_SHA256 repository variable."
keytool -list -v -alias nocturne -keystore "$1"
