#!/bin/sh
here=$(dirname "$0")
echo 'An error occurred (TargetNotConnected) when calling the StartSession operation' >&2
session-manager-plugin &
while [ ! -e "$here/plugin" ]; do sleep 0.01; done
exit 254
