#!/bin/bash
# Puts the app in a disk image: dmg.sh <signing identity, or - for none> <app> <disk image>
source "$(dirname "$0")/common.sh"

[[ $# == 3 ]] || fail "usage: dmg.sh <identity|-> <app> <disk image>"
identity=$1
app=$2
image=$3

content=$(mktemp -d)
trap 'rm -rf "$content"' EXIT
# Keeps the signature and the stapled notarization.
ditto "$app" "$content/$(basename "$app")"
ln -s /Applications "$content/Applications"
hdiutil create -quiet -ov -volname "$(setting name)" -srcfolder "$content" -format ULMO "$image"
if [[ $identity != - ]]; then
    codesign --timestamp --sign "$identity" "$image"
fi
