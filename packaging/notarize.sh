#!/bin/bash
# Has Apple check an app or a disk image, and staples the result to it: notarize.sh <app or disk image>
# Reads NOTARY_KEY, NOTARY_KEY_ID and NOTARY_ISSUER_ID, see README.md.
source "$(dirname "$0")/common.sh"

[[ $# == 1 ]] || fail "usage: notarize.sh <app or disk image>"
[[ -n ${NOTARY_KEY:-} && -n ${NOTARY_KEY_ID:-} && -n ${NOTARY_ISSUER_ID:-} ]] ||
    fail "NOTARY_KEY, NOTARY_KEY_ID and NOTARY_ISSUER_ID have to be set"
subject=$1

private=$(mktemp -d)
trap 'rm -rf "$private"' EXIT
key=$private/key.p8
printf '%s\n' "$NOTARY_KEY" >"$key"
notary() { xcrun notarytool "$@" --key "$key" --key-id "$NOTARY_KEY_ID" --issuer "$NOTARY_ISSUER_ID"; }

upload=$subject
if [[ -d $subject ]]; then
    upload=$private/app.zip
    ditto -c -k --keepParent "$subject" "$upload"
fi
# It also succeeds when Apple refuses.
answer=$(notary submit "$upload" --wait --timeout 45m --output-format json)
if [[ $(jq -r .status <<<"$answer") != Accepted ]]; then
    notary log "$(jq -r .id <<<"$answer")" >&2 || true
    fail "Apple did not accept $subject"
fi
xcrun stapler staple "$subject"
