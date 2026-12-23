#!/bin/sh
echo 'Error when retrieving token from sso: Token has expired and refresh failed' >&2
exit 255
