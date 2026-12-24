#!/bin/bash
# Builds the three programs for one processor: build.sh <arm64|x86_64> <folder for them>
source "$(dirname "$0")/common.sh"

[[ $# == 2 ]] || fail "usage: build.sh <arm64|x86_64> <folder>"
architecture=$1
case $architecture in
    arm64) target=aarch64-apple-darwin ;;
    x86_64) target=x86_64-apple-darwin ;;
    *) fail "$architecture is not arm64 or x86_64" ;;
esac
mkdir -p "$2"
folder=$(cd "$2" && pwd)
cd "$root"

MACOSX_DEPLOYMENT_TARGET=$(setting minimum_macos)
export MACOSX_DEPLOYMENT_TARGET
# Otherwise the programs hold paths of the Mac that built them, with its user's name.
export RUSTFLAGS="--remap-path-prefix=$HOME=/home --remap-path-prefix=$root=/datawicket"
export CFLAGS="-ffile-prefix-map=$HOME=/home"
export CXXFLAGS=$CFLAGS

# The Metal compiler always writes down where it ran, so that has to be outside the home folder.
CARGO_TARGET_DIR=$(mktemp -d)
export CARGO_TARGET_DIR
trap 'rm -rf "$CARGO_TARGET_DIR"' EXIT

# The About window links to the source of exactly this, also in a trial. No commit has local changes.
if commit=$(git rev-parse HEAD) && changes=$(git status --porcelain) && [[ -z $changes ]]; then
    export DATAWICKET_COMMIT=$commit
fi

# One command, so that all three have the same dependencies.
cargo build --release --locked --target "$target" -p datawicket -p datawicket-mcp -p datawicket-js

for program in "$APP" "$BRIDGE" "$SCRIPT"; do
    cp "$CARGO_TARGET_DIR/$target/release/$program" "$folder/$program"
done
