#!/bin/bash
# Makes and signs the app from what build.sh made:
#   bundle.sh <signing identity, or - for none> <folder for the app> <folder of programs>...
# With the programs of both processors, the app runs on both.
source "$(dirname "$0")/common.sh"

[[ $# -ge 3 ]] || fail "usage: bundle.sh <identity|-> <folder> <programs>..."
identity=$1
app="$2/$(setting name).app"
shift 2
bundle_id=$(setting bundle_id)

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"

for program in "$APP" "$BRIDGE" "$SCRIPT"; do
    lipo -create "${@/%//$program}" -output "$app/Contents/MacOS/$program"
    # What CI passes from one job to the next is not executable any more.
    chmod 755 "$app/Contents/MacOS/$program"
done

icons=$(mktemp -d)
trap 'rm -rf "$icons"' EXIT
mkdir "$icons/app.iconset"
for size in 16 32 128 256 512; do
    for scale in 1 2; do
        pixels=$((size * scale))
        [[ $scale == 1 ]] && suffix="" || suffix=@2x
        sips -s format png -z $pixels $pixels "$root/$(setting icon)" \
            --out "$icons/app.iconset/icon_${size}x$size$suffix.png" >/dev/null
    done
done
iconutil -c icns "$icons/app.iconset" -o "$app/Contents/Resources/app.icns"

cp "$root/LICENSE" "$root/NOTICE" "$root/packaging/third-party-licences.txt" "$app/Contents/Resources/"

# A login item that needs an argument is started from here, see T26.
if [[ -d $root/packaging/launch-agents ]]; then
    mkdir -p "$app/Contents/Library/LaunchAgents"
    cp "$root"/packaging/launch-agents/*.plist "$app/Contents/Library/LaunchAgents/"
fi

plist="$app/Contents/Info.plist"
plutil -create xml1 "$plist"
text() { plutil -insert "$1" -string "$2" "$plist"; }
text CFBundleDevelopmentRegion en
text CFBundleDisplayName "$(setting name)"
text CFBundleExecutable "$APP"
text CFBundleIconFile app
text CFBundleIdentifier "$bundle_id"
text CFBundleInfoDictionaryVersion 6.0
text CFBundleName "$(setting name)"
text CFBundlePackageType APPL
text CFBundleShortVersionString "$(version)"
text CFBundleVersion "$(version)"
text LSApplicationCategoryType "$(setting category)"
text LSMinimumSystemVersion "$(setting minimum_macos)"
text NSHumanReadableCopyright "$(setting copyright)"
text NSLocalNetworkUsageDescription "$(setting local_network_reason)"
plutil -insert NSHighResolutionCapable -bool true "$plist"

# Apple's clock signs along only with a real identity.
timestamp=$([[ $identity == - ]] && echo --timestamp=none || echo --timestamp)
sign() { codesign --force --options runtime "$timestamp" --sign "$identity" "$@"; }

# From the inside out. `--deep` would give all three the entitlements of the app.
sign --entitlements "$root/crates/js/sandbox/entitlements.plist" "$app/Contents/MacOS/$SCRIPT"
sign --identifier "$BRIDGE" "$app/Contents/MacOS/$BRIDGE"
sign "$app"

echo "$app"
