# shellcheck shell=bash disable=SC2034
# Sourced by the other scripts.
set -euo pipefail

fail() {
    echo "$(basename "$0"): $*" >&2
    exit 1
}

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)

# Every value in app.toml is a text on a line of its own.
setting() {
    local value
    value=$(sed -n "s/^$1 = \"\(.*\)\"\$/\1/p" "$root/packaging/app.toml")
    [[ -n $value ]] || fail "packaging/app.toml has no $1"
    printf '%s\n' "$value"
}

version() {
    sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"$/\1/p' "$root/Cargo.toml"
}

readonly APP=datawicket
readonly BRIDGE=datawicket-mcp
readonly SCRIPT=datawicket-script
