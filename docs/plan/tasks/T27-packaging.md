# T27 Packaging and signing

**Needs:** T24, T26. **Owns:** `packaging/`, release workflow.

**From a person:** the first signed trial, and the checks below in the order of `packaging/README.md`.

## Build

How to release, the secrets and the checks for a person are in [packaging/README.md](../../../packaging/README.md). The reasons for the larger choices are in `01-architecture.md`, "The app bundle".

- Name, icon, bundle id and the oldest macOS come from `packaging/app.toml`. The bundle id must be `BUNDLE_ID` in `crates/mcp-bridge`, or the bridge cannot start the app.
- `DataWicket.app` runs on Apple Silicon and Intel, with `datawicket-mcp` and `datawicket-script` in `Contents/MacOS`. A release build looks for `datawicket-script` only next to itself, and runs no script without it.
- All three come from one `cargo build`. The app refuses a copy of `datawicket-script` built from a different source of `crates/js`, but not one that differs only elsewhere, such as in a dependency.
- `packaging/bundle.sh` signs from the inside out, all with the same team and the hardened runtime. Never with `--deep`: that would replace the entitlements of `datawicket-script` with those of the app.
  - `datawicket-script` has exactly the entitlement in `crates/js/sandbox/entitlements.plist`, which puts it in the App Sandbox. Its bundle id is the app's with `.script` at the end, from `crates/js/sandbox/Info.plist`. Give it no Keychain access group: a script that takes it over must not be able to read passwords.
  - `datawicket-mcp` has that name as its identifier. The app checks it, and the team.
  - The app and the bridge have no entitlements. If something ever fails without one, note the reason here.
- `packaging/check.sh` checks, for each kind of processor, the identifier, the team, the hardened runtime, the entitlements and the oldest macOS of all three programs. It also checks the list of programs and launch agents, the ids and the version, that the licences are there, and that nothing for development and no path of the building Mac is inside. `check.sh release` also wants a Developer ID, the notarization and both kinds of processor.
- Files for launch at login (T26) go into `packaging/launch-agents/`. `bundle.sh` copies them and `check.sh` checks them. The login item that every app has cannot pass `--background`.
- Updates: ask GitHub at most once a day. Only for a newer version, the sidebar has a quiet line that opens the download page. No self-update in v1.
- The About window has our own licence, a link to the source of exactly this build, as the GPL requires, and the licences of others.
- `packaging/licences.sh` writes the third-party licences with `cargo about`, and adds the notices and nested licence files that it finds in the source of each crate. What is only in the head of a C file, such as PostgreSQL inside `pg_query` and the Unicode tables of QuickJS, is in `licenses/`. Found by looking for such files in all crates that ship, and for copyright lines in the C code of those that have any.

## Known limits

- The question to GitHub does not use the proxy of the system. Without internet at that moment, the next one is a day later.
- The text in the About window cannot be selected.
- Trials and the release of a version have the same version number inside. Only the commit that the link to the source opens tells them apart. A build from a checkout with local changes, or without git, links to the tag.
- An app that is opened from the disk image or from Downloads may run from a temporary place that macOS picks. An agent connected from there would lose its bridge. The Agents page (T25) has to refuse that.

## What was tried without a certificate

- The whole bundle, for both kinds of processor, passes `check.sh trial`. Broken ones were refused, each for its own reason.
- MongoDB scripts ran against MongoDB 6 and 8 in the sandboxed, hardened `datawicket-script` of a release build, started by a test program next to it, on Apple Silicon and, with Rosetta, for Intel. Without the program or without its entitlement, no script ran.
- A bridge started through a link, as Homebrew makes it, was recognised by a debug stand-in for the app, also after the app was replaced. A copy elsewhere was refused.

## Done when

- [ ] A release tag gives a signed, notarized DMG that opens on a Mac that has never seen the app.
- [ ] Agents approved in one version still work after updating to the next.
- [ ] The Keychain does not prompt after an update.
- [ ] The signed app accepts its own bridge and refuses one signed by another team. T09 could not test this without a certificate.
- [ ] The signed app runs a MongoDB script on Apple Silicon and Intel, also after an update. It refuses to when `datawicket-script` is missing or signed without its entitlement. T29 could test this only with ad hoc signatures.
- [ ] With the app closed and an agent that asks: the bridge starts the app with `open -g -b <bundle id> --args --background`, no window opens, a notification of macOS appears with the app's name and icon, a click on it opens the small window, the rows reach the agent, and no Dock icon stays. T26 could check this only with a development build that was started by hand, without notifications.
- [ ] A notification goes away when its request is answered or expires. A click on an old one, also from before a restart, opens nothing.
- [ ] "Open at login" adds the login item, and the app starts at the next login without a window. Turned off in System Settings, it stays off, and the app does not offer it again. Opening the app while the copy from login runs opens the window of that copy.
- [ ] `codesign --verify --deep --strict` and `spctl --assess` pass in CI.
