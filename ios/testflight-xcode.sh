#!/usr/bin/env bash
# Apple requires the iOS 26 SDK or newer for App Store Connect uploads.
set -Eeuo pipefail

for application in /Applications/Xcode*.app; do
    developer_dir="$application/Contents/Developer"
    [[ -d "$developer_dir" ]] || continue
    sdk="$(DEVELOPER_DIR="$developer_dir" xcrun --sdk iphoneos --show-sdk-version 2>/dev/null)" || continue
    if [[ "$sdk" =~ ^[0-9]+\.[0-9]+ ]] && (( ${sdk%%.*} >= 26 )); then
        printf 'DEVELOPER_DIR=%s\n' "$developer_dir" >> "$GITHUB_ENV"
        DEVELOPER_DIR="$developer_dir" xcodebuild -version
        echo "Using iOS SDK $sdk."
        exit 0
    fi
done

echo 'App Store uploads require Xcode with iOS SDK 26 or newer.' >&2
exit 1
