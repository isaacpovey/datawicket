#!/bin/sh
here=$(dirname "$0")
echo $$ > "$here/plugin.new"
mv "$here/plugin.new" "$here/plugin"
exec sleep 300
