#!/bin/bash
# Prints the Homebrew cask of a release: cask.sh <its tag without the v> <disk image>
source "$(dirname "$0")/common.sh"

[[ $# == 2 ]] || fail "usage: cask.sh <version> <disk image>"
[[ $(setting minimum_macos) == 13.0 ]] || fail "the cask still says :ventura"
name=$(setting name)
bundle_id=$(setting bundle_id)
checksum=$(shasum -a 256 "$2" | cut -d ' ' -f 1)

cat <<END
cask "$APP" do
  version "$1"
  sha256 "$checksum"

  url "https://github.com/isaacpovey/datawicket/releases/download/v#{version}/$name-#{version}.dmg"
  name "$name"
  desc "Database client for PostgreSQL and MongoDB that AI agents can use too"
  homepage "https://github.com/isaacpovey/datawicket"

  depends_on macos: :ventura

  app "$name.app"
  binary "#{appdir}/$name.app/Contents/MacOS/$BRIDGE"

  # Also before an upgrade: a running app does not trust the programs of another version
  uninstall quit: "$bundle_id"

  zap trash: "~/Library/Application Support/$name"
end
END
