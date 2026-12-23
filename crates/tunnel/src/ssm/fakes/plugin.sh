#!/bin/sh
here=$(dirname "$0")
echo $$ > "$here/plugin.new"
mv "$here/plugin.new" "$here/plugin"
while [ ! -s "$here/port" ]; do sleep 0.01; done
exec nc -lk 127.0.0.1 "$(cat "$here/port")"
