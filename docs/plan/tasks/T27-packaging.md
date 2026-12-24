# T27 Packaging and signing

**Needs:** T24, T26. **Owns:** `packaging/`, release workflow.

**From a person:** Apple Developer ID certificate and notary credentials as CI secrets.

## Build

- `DataWicket.app` for Apple Silicon and Intel, with `datawicket-mcp` in `Contents/MacOS`. Name, bundle id and icon come from `packaging/app.toml`. The bundle id must be `BUNDLE_ID` in `crates/mcp-bridge`, or the bridge cannot start the app. Build the `.icns` from `icon/icon.svg`.
- Put `datawicket-script` (`cargo build --release -p datawicket-js`) in `Contents/MacOS` too, for Apple Silicon and Intel. A release build of the app looks for it only next to itself, and runs no script without it.
  - Build it from the same commit as the app. The app refuses a copy built from a different source of `crates/js`, but not one that differs only elsewhere, such as in a dependency.
  - Sign it before the app, with the same team, the hardened runtime and exactly the entitlement in `crates/js/sandbox/entitlements.plist`. That puts it in the App Sandbox. It ran with the hardened runtime in a trial, and needs no other entitlement:
    `codesign --force --timestamp --options runtime --entitlements crates/js/sandbox/entitlements.plist --sign <identity> Contents/MacOS/datawicket-script`
  - Do not sign with `--deep`. That would replace its entitlements with those of the app.
  - Its bundle id is in `crates/js/sandbox/Info.plist` and is part of the binary. Keep it the app's bundle id with `.script` at the end, and never the app's own. Give it no Keychain access group: a script that takes it over must not be able to read passwords.
  - Check the result: `codesign -d --entitlements -` shows only `com.apple.security.app-sandbox`, and the identifier ends in `.script`. The app refuses to run scripts if the sandbox is missing.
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
- [ ] The signed app runs a MongoDB script on Apple Silicon and Intel, also after an update. It refuses to when `datawicket-script` is missing or signed without its entitlement. T29 could test this only with ad hoc signatures.
- [ ] `codesign --verify --deep --strict` and `spctl --assess` pass in CI.
