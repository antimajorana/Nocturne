#!/usr/bin/env bash
# Populate Xcode metadata and the App Store icon asset for the Cargo-built iOS bundles.
set -Eeuo pipefail

bundle="$1"
sdk_version="$(xcrun --sdk iphoneos --show-sdk-version)"
sdk_build="$(xcrun --sdk iphoneos --show-sdk-build-version)"
xcode="$(xcodebuild -version)"
host_build="$(sw_vers -buildVersion)"
partial_plist=""

if [[ "$#" == 2 ]]; then
    work="$2"
    iconset="$work/Nocturne.xcassets/AppIcon.appiconset"
    build="$work/compiled-assets"
    mkdir -p "$iconset" "$build"
    printf '{"info":{"author":"xcode","version":1}}\n' > "$work/Nocturne.xcassets/Contents.json"
    printf '%s\n' '{"images":[{"filename":"AppIcon.png","idiom":"universal","platform":"ios","size":"1024x1024"}],"info":{"author":"xcode","version":1}}' > "$iconset/Contents.json"
    cp "$bundle/AppIcon1024x1024.png" "$iconset/AppIcon.png"
    partial_plist="$work/asset-info.plist"
    xcrun --sdk iphoneos actool "$work/Nocturne.xcassets" --compile "$build" \
        --platform iphoneos --minimum-deployment-target 15.0 --target-device iphone --target-device ipad \
        --app-icon AppIcon --output-partial-info-plist "$partial_plist" --errors --warnings
    cp "$build/Assets.car" "$bundle/Assets.car"
fi

python3 - "$bundle/Info.plist" "$sdk_version" "$sdk_build" "$xcode" "$host_build" "$partial_plist" <<'PY'
import plistlib
import sys
from pathlib import Path

path, sdk, sdk_build, xcode, host_build, partial = sys.argv[1:]
info = Path(path)
plist = plistlib.loads(info.read_bytes())
version_line, build_line = xcode.splitlines()[:2]
version = version_line.removeprefix("Xcode ")
major, minor, *patch = (int(field) for field in version.split("."))
plist.update(
    BuildMachineOSBuild=host_build,
    DTPlatformName="iphoneos",
    DTPlatformVersion=sdk,
    DTPlatformBuild=sdk_build,
    DTSDKName=f"iphoneos{sdk}",
    DTSDKBuild=sdk_build,
    DTXcode=f"{major * 100 + minor * 10 + (patch[0] if patch else 0):04d}",
    DTXcodeBuild=build_line.removeprefix("Build version "),
)
if partial:
    asset_info = plistlib.loads(Path(partial).read_bytes())
    icon_name = asset_info["CFBundleIcons"]["CFBundlePrimaryIcon"]["CFBundleIconName"]
    for key in ("CFBundleIcons", "CFBundleIcons~ipad"):
        plist[key]["CFBundlePrimaryIcon"]["CFBundleIconName"] = icon_name
info.write_bytes(plistlib.dumps(plist))
PY
