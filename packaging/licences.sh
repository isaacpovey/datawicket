#!/bin/bash
# Writes the licences of everything in the app that others wrote to third-party-licences.txt.
# The About window shows it, and CI makes it again to see that it is up to date.
# Needs cargo-about 0.9.3 (cargo install --locked cargo-about@0.9.3 --features cli) and jq.
source "$(dirname "$0")/common.sh"

cd "$root"
found=$(mktemp)
warnings=$(mktemp)
list=$(mktemp)
trap 'rm -f "$found" "$warnings" "$list"' EXIT
cargo about generate --config packaging/about.toml --workspace --locked --fail \
    --format json --output-file "$found" 2>&1 | tee "$warnings" >&2
# It goes on without the text of a file that changed.
if grep -q "checksum mismatch" "$warnings"; then
    fail "read the changed licence and correct its checksum in packaging/about.toml"
fi

line=$(printf '=%.0s' {1..80})

{
    cat NOTICE
    for text in licenses/*.txt; do
        printf '\n%s\n%s\n%s\n\n' "$line" "$text" "$line"
        cat "$text"
    done
    # Copies of a licence often differ only in spaces and line breaks.
    jq --raw-output --arg line "$line" '
        [.licenses[]
            | .crates = [.used_by[].crate | select(.name | startswith("datawicket") | not) | "\(.name) \(.version)"]
            | select(.crates != [])]
        | group_by([.id, (.text | gsub("\\s+"; " ") | gsub("^ | $"; ""))])
        | sort_by(.[0].id, ([.[].crates[]] | min))[]
        | "\n\($line)\n\(.[0].id), used by \([.[].crates[]] | unique | join(", "))\n\($line)\n\n\(map(.text) | min)"
    ' "$found"
} | tr -d '\r' >"$list"

one_line() { LC_ALL=C tr -s '[:space:]' ' ' <"$1"; }
known=$(one_line "$list")

# Crates name the code that they copied from others in files that cargo about does not read.
jq --raw-output '[.licenses[].used_by[].crate | select(.source) | "\(.name) \(.version)\t\(.manifest_path)"] | unique[]' "$found" |
    while IFS=$'\t' read -r crate manifest; do
        cd "$(dirname "$manifest")"
        find . -type f \( -iname 'notice*' -o -iname 'copyright*' -o -iname 'copying*' -o -iname '*third[-_]party*' \
            -o -path './*/*' -iname 'licen[sc]e*' \) ! -name '*.rs' ! -name '*.svg' \
            ! -ipath '*test*' ! -path './examples/*' ! -path '*wasm*' ! -path '*wasi*' |
            LC_ALL=C sort | while read -r file; do
            # Covers Apple's texts in its documentation, which the app does not contain.
            [[ $crate/$file != security-framework\ */./THIRD_PARTY ]] || continue
            [[ $known == *"$(one_line "$file")"* ]] ||
                printf '\n%s\n%s of %s\n%s\n\n%s\n' "$line" "${file#./}" "$crate" "$line" "$(<"$file")"
        done
    done | tr -d '\r' >>"$list"
cp "$list" packaging/third-party-licences.txt
