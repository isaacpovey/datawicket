# T22 Palette, history and saved queries

**Needs:** T16. **Owns:** `crates/app/src/{palette,history,saved}/`.

**Mock-up:** `10-command-palette-light.webp`.

## Build

- `⌘K` searches tables, collections, columns, saved queries, history, connections and open tabs together. `>` limits it to commands.
- Every app action is a command and shows its shortcut.
- Results from the current connection first, then recent, then the rest. Connections that are closed are searched from the last saved catalog, without connecting.
- `↵` opens data, `⌘↵` opens a console, `⌥↵` opens structure.
- History page: search, filter by connection, agent or you, and outcome. Open puts the text in a new tab and does not run it.
- Saved queries: name, optional connection, rename, delete. They work with folders of connections: a query saved with no connection asks which one to use.
- Settings (`⌘,`): one page with Theme: System, Light or Dark. Saved in the store's `Settings`.

## Done when

- [ ] Matches the mock-up in both themes.
- [ ] First results within 16 ms over 50,000 objects.
- [ ] Unit tests for ranking.
- [ ] Choosing Light or Dark in Settings changes every open window at once and is kept after a restart. System follows macOS.
