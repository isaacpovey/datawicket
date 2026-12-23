#!/bin/sh
# Stands in for `aws`. Runs from the folder it is linked into.
here=$(dirname "$0")
# More than a pipe holds, so this only gets further if somebody reads it.
head -c 300000 /dev/zero >&2
printf '%s\n' "$@" > "$here/arguments.new"
session-manager-plugin &
mv "$here/arguments.new" "$here/arguments"
wait
