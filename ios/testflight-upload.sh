#!/usr/bin/env bash
# Send an already verified IPA to App Store Connect. Call only from the manual workflow.
set -Eeuo pipefail
umask 077

ipa="$1"
[[ -s "$ipa" ]] || { echo 'The verified IPA is missing.' >&2; exit 1; }
: "${RUNNER_TEMP:?}" "${ASC_KEY_ID:?}" "${ASC_ISSUER_ID:?}" "${ASC_PRIVATE_KEY_BASE64:?}"
[[ "$ASC_KEY_ID" =~ ^[A-Z0-9]{10}$ && "$ASC_ISSUER_ID" =~ ^[[:xdigit:]]{8}(-[[:xdigit:]]{4}){3}-[[:xdigit:]]{12}$ ]] || {
    echo 'Invalid App Store Connect API key or issuer ID.' >&2
    exit 1
}

private_dir="$(mktemp -d "$RUNNER_TEMP/ios-testflight-upload.XXXXXX")"
trap 'rm -rf -- "$private_dir"' EXIT
trap 'exit 1' HUP INT TERM
key="$private_dir/Auth_$ASC_KEY_ID.p8"
printf '%s' "$ASC_PRIVATE_KEY_BASE64" | /usr/bin/base64 -D > "$key"
unset ASC_PRIVATE_KEY_BASE64
openssl pkey -in "$key" -passin pass: -noout >/dev/null

export API_PRIVATE_KEYS_DIR="$private_dir"
xcrun altool --validate-app --type ios --file "$ipa" --apiKey "$ASC_KEY_ID" --apiIssuer "$ASC_ISSUER_ID"
xcrun altool --upload-app --type ios --file "$ipa" --apiKey "$ASC_KEY_ID" --apiIssuer "$ASC_ISSUER_ID"
