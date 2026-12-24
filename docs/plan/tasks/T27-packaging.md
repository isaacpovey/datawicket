# T27 Packaging and signing

**Needs:** T24, T26. **Owns:** `packaging/`, release workflow.

**From a person:** Apple Developer ID certificate and notary credentials as CI secrets.

## Build

- `DataWicket.app` for Apple Silicon and Intel, with `datawicket-mcp` in `Contents/MacOS`. Name, bundle id and icon come from `packaging/app.toml`. The bundle id must be `BUNDLE_ID` in `crates/mcp-bridge`, or the bridge cannot start the app. Build the `.icns` from `icon/icon.svg`.
- Put `datawicket-script` (`cargo build --release -p datawicket-js`) in `Contents/MacOS` too, for Apple Silicon and Intel. The app looks for it only next to itself, and runs no script without it.
  - Build it from the same commit as the app. The app refuses a copy whose source differs.
  - Sign it before the app, with the same team, the identifier `datawicket-script`, the hardened runtime and no entitlements. QuickJS compiles nothing to machine code, so it needs none for that.
  - Never give it the app's identifier or a Keychain access group. A script that takes it over must not be able to read passwords.
- Hardened runtime. No entitlements unless something fails without one; note the reason for each.
- Sign the bridge and the app with the same team, and the bridge with the identifier `datawicket-mcp`. Release builds check the bridge by signature and leave out the debug path check. Leave out `DATAWICKET_DEV_SECRETS` and `DATAWICKET_DEV_LINK_FOLDER` too.
- Notarize, staple, DMG, Homebrew cask with `datawicket-mcp` linked into `bin`.
- Updates: check GitHub releases once a day, show a quiet line in the sidebar, open the download page. No self-update in v1.
- Third-party licences in the About window, made by `cargo about` plus the PostgreSQL License, which it misses because it covers C code inside `pg_query`, with our own licence and a link to the source for that version, as the GPL requires.
- Release notes from PR titles.

## Done when

- [ ] A release tag gives a signed, notarized DMG that opens on a Mac that has never seen the app.
- [ ] Agents approved in one version still work after updating to the next.
- [ ] The Keychain does not prompt after an update.
- [ ] The signed app accepts its own bridge and refuses one signed by another team. T09 could not test this without a certificate.
- [ ] The signed app runs a MongoDB script on both processors. Without `datawicket-script` it says that the installation is incomplete.
- [ ] `codesign --verify --deep --strict` and `spctl --assess` pass in CI.
