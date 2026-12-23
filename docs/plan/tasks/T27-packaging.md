# T27 Packaging and signing

**Needs:** T24, T26. **Owns:** `packaging/`, release workflow.

**From a person:** Apple Developer ID certificate and notary credentials as CI secrets.

## Build

- `DataWicket.app` for Apple Silicon and Intel, with `datawicket-mcp` in `Contents/MacOS`. Name, bundle id and icon come from `packaging/app.toml`. Build the `.icns` from `icon/icon.svg`.
- Hardened runtime. No entitlements unless something fails without one; note the reason for each.
- Sign the bridge and the app with the same team. Release builds check the bridge by signature and leave out the debug path check. Leave out `DATAWICKET_DEV_SECRETS` too.
- Notarize, staple, DMG, Homebrew cask with `datawicket-mcp` linked into `bin`.
- Updates: check GitHub releases once a day, show a quiet line in the sidebar, open the download page. No self-update in v1.
- Third-party licences in the About window, made by `cargo about`, with our own licence and a link to the source for that version, as the GPL requires.
- Release notes from PR titles.

## Done when

- [ ] A release tag gives a signed, notarized DMG that opens on a Mac that has never seen the app.
- [ ] Agents approved in one version still work after updating to the next.
- [ ] The Keychain does not prompt after an update.
- [ ] `codesign --verify --deep --strict` and `spctl --assess` pass in CI.
