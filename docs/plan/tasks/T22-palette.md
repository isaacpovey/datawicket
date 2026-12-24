# T22 Palette, history and saved queries

**Needs:** T16. **Owns:** `crates/app/src/{palette,history,saved}/`.

**Mock-up:** `10-command-palette-light.webp`.

## Build

**Palette**
- `⌘K` searches tables, collections, columns, saved queries, history, connections and open tabs together. `>` limits it to commands.
- Every app action is a command and shows its shortcut. The list holds what the menu bar offers and what acts on a selection, as far as it applies to what had the keyboard.
- How well the name fits comes first. Among equals: results from the current connection, then recent, then the rest. A table is worth more than its columns.
- Connections that are closed are searched from the last saved catalog, without connecting. The names are saved each time a connection opens and after a run in the app that may have changed the schema, which on MongoDB is every write, up to 32 MB for each connection. Suggestions (T17) use the same answer, so the server is asked once. When that fails, the last names stay. When the connection is edited to lead to another server or database, they are forgotten. Fields of collections are not among them, because finding those takes a sample of every collection.
- `↵` opens data, `⌘↵` opens a console, `⌥↵` opens structure. Until T20, `↵` selects the table in the sidebar. When the table is gone, a message says so. `⌥↵` comes with T21. `Shell::open_object` and `Palette::ways` are the places to change. On a collection, `⌘↵` opens a console on its database.
- History in the palette holds only your own runs, each text once for each connection. Only the first 200 characters of a run are searched here. The history page searches the whole text, and also what agents ran.

**Pages.** One tab each, opened from the sidebar or the palette, and not restored after a restart.
- History: search, filter by connection, agent or you, and outcome. Open puts the text in a new tab and does not run it.
- Saved queries: name, optional connection, rename, delete. They work with folders of connections: a query saved with no connection asks which one to use when more than one fits. When only one fits, it opens there. Opening runs nothing.
- The database that a script ran on is not saved with a run or a query yet ([#57](https://github.com/isaacpovey/datawicket/issues/57)). They open on the connection's own, and the picker shows it.
- `⌘S` in a console asks for a name the first time and saves over the query afterwards. The tab has the name of the query, also after a restart, and closing it asks only when its text differs from what is saved.
- Settings (`⌘,`): one page with Theme: System, Light or Dark. Saved in the store's `Settings`.

**Where the mock-up does not hold**
- The hints at the bottom name what the keys do now, so "open data" reads "show in sidebar" until T20, and "structure" is missing until T21.

## Known limits

The names of all connections stay in memory while the app runs. Measured with ten connections and six columns for each table (release build, Apple M3 Pro):

| Tables in each connection | Added memory | Time to load all ten |
|---|---|---|
| 500 (normal) | 9 MB | 0.02 s |
| 50,000 (extreme) | 360 MB | 1.6 s |

Letting go of the names while no window is open is a separate issue.

## Done when

- [ ] Matches the mock-up in both themes.
- [ ] First results within 16 ms over 50,000 objects.
- [ ] Unit tests for ranking.
- [ ] Choosing Light or Dark in Settings changes every open window at once and is kept after a restart. System follows macOS.
