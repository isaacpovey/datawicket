#!/bin/bash
# Refuses an app that is not put together or signed as it has to be:
#   check.sh <trial|release> <app>
# A trial may be signed by nobody and run on one kind of processor only. A release has to be
# signed with a Developer ID, notarized and stapled, and run on both.
source "$(dirname "$0")/common.sh"

[[ $# == 2 && $1 =~ ^(trial|release)$ ]] || fail "usage: check.sh <trial|release> <app>"
kind=$1
app=$2
programs="$app/Contents/MacOS"
bundle_id=$(setting bundle_id)
minimum_macos=$(setting minimum_macos)
expected_version=$(version)

# Compares what a command prints: is <what it is> <expected> <command>...
# It runs the command itself, because bash ignores a failure inside an argument.
is() {
    local what=$1 expected=$2 actual
    shift 2
    actual=$("$@") || fail "$what could not be read"
    [[ $actual == "$expected" ]] || fail "$what is \"$actual\" and not \"$expected\""
}

info() { plutil -extract "$1" raw "$app/Contents/Info.plist"; }
# The output is read to its end, or codesign fails on a closed pipe.
# Each kind of processor has a signature of its own.
signature() { codesign --display --verbose=4 --architecture "$2" "$1" 2>&1; }
signed() { signature "$1" "$2" | sed -n "s/^$3=//p"; }
entitlements() { codesign --display --entitlements - --xml --architecture "$2" "$1" 2>/dev/null; }
as_json() { plutil -convert json -o - -- "$1"; }
entitlements_as_json() { entitlements "$1" "$2" | as_json -; }
oldest_macos() { vtool -arch "$2" -show-build "$1" | awk '$1 == "minos" { print $2 }'; }
files() { [[ ! -d $1 ]] || ls "$1"; }

check_contents() {
    is "The list of programs" "$APP"$'\n'"$BRIDGE"$'\n'"$SCRIPT" files "$programs"
    is "The bundle id" "$bundle_id" info CFBundleIdentifier
    is "The version" "$expected_version" info CFBundleShortVersionString
    is "The oldest macOS" "$minimum_macos" info LSMinimumSystemVersion
    local file
    for file in app.icns LICENSE NOTICE third-party-licences.txt; do
        [[ -s $app/Contents/Resources/$file ]] || fail "$file is missing"
    done
}

check_launch_agents() {
    local agent label expected
    expected=$(files "$root/packaging/launch-agents")
    is "The list of launch agents" "$expected" files "$app/Contents/Library/LaunchAgents"
    for agent in "$app"/Contents/Library/LaunchAgents/*.plist; do
        [[ -e $agent ]] || return 0
        label=$(plutil -extract Label raw "$agent")
        is "The name of a launch agent" "$label.plist" basename "$agent"
        [[ $label == "$bundle_id".* ]] || fail "the launch agent $label is not named after the app"
        is "What $label starts" "Contents/MacOS/$APP" plutil -extract BundleProgram raw "$agent"
    done
}

check_program() {
    local program=$programs/$1 architecture
    is "The processors of $1" "$architectures" lipo -archs "$program"
    for architecture in $architectures; do
        is "The oldest macOS of $1 for $architecture" "$minimum_macos" oldest_macos "$program" "$architecture"
    done
    # Only debug builds may be talked out of the Keychain or into another socket.
    if LC_ALL=C grep -aq DATAWICKET_DEV "$program"; then
        fail "$1 was built with what is only for development"
    fi
    if LC_ALL=C grep -aqE '/Users/[^/]+/' "$program"; then
        fail "$1 holds paths of the Mac that built it"
    fi
}

check_signature() {
    local program=$programs/$1 identifier=$2 architecture=$3 flags
    is "The identifier of $1 for $architecture" "$identifier" signed "$program" "$architecture" Identifier
    flags=$(signature "$program" "$architecture" | sed -n 's/^CodeDirectory.*flags=[^(]*(\([^)]*\)).*/\1/p') ||
        fail "the signature of $1 for $architecture could not be read"
    [[ ,$flags, == *,runtime,* ]] || fail "$1 for $architecture does not have the hardened runtime"
    is "The team of $1 for $architecture" "$team" signed "$program" "$architecture" TeamIdentifier
}

check_entitlements() {
    local architecture=$1 program expected
    for program in "$APP" "$BRIDGE"; do
        is "The entitlements of $program for $architecture" "" entitlements "$programs/$program" "$architecture"
    done
    expected=$(as_json "$root/crates/js/sandbox/entitlements.plist")
    is "The entitlements of $SCRIPT for $architecture" "$expected" \
        entitlements_as_json "$programs/$SCRIPT" "$architecture"
}

# What the app asks of its bridge, in `DeveloperId::requirement` in crates/link/src/code.rs.
check_developer_id() {
    local identifier=$2 architecture
    codesign --verify --strict --check-notarization -R="anchor apple generic and identifier \"$identifier\" and certificate leaf[subject.OU] = \"$team\" and certificate 1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13] exists" \
        "$programs/$1" || fail "$1 is not signed with a Developer ID"
    for architecture in $architectures; do
        [[ -n $(signed "$programs/$1" "$architecture" Timestamp) ]] ||
            fail "$1 for $architecture has no trusted time in its signature"
    done
}

check_release() {
    [[ $architectures == *arm64* && $architectures == *x86_64* ]] || fail "it runs only on $architectures"
    check_developer_id "$APP" "$bundle_id"
    check_developer_id "$BRIDGE" "$BRIDGE"
    check_developer_id "$SCRIPT" "$bundle_id.script-runner"
    xcrun stapler validate "$app" || fail "the notarization is not stapled to the app"
    spctl --assess --type execute --verbose=2 "$app" || fail "macOS would not open the app"
}

check_contents
check_launch_agents
architectures=$(lipo -archs "$programs/$APP")
team=$(signed "$programs/$APP" "${architectures%% *}" TeamIdentifier) ||
    fail "the signature of $APP could not be read"
script_id=$bundle_id.script-runner
if [[ $team == "not set" ]]; then
    script_id=$bundle_id.script-development
fi
for program in "$APP" "$BRIDGE" "$SCRIPT"; do
    check_program "$program"
done
for architecture in $architectures; do
    check_signature "$APP" "$bundle_id" "$architecture"
    check_signature "$BRIDGE" "$BRIDGE" "$architecture"
    check_signature "$SCRIPT" "$script_id" "$architecture"
    check_entitlements "$architecture"
done
codesign --verify --deep --strict "$app" || fail "the signature is broken"
if [[ $kind == release ]]; then
    check_release
fi
echo "$app is a good $kind"
