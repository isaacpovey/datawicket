# T22 Palette, history and saved queries

**Needs:** T16. **Owns:** `crates/app/src/{palette,history,saved}/`.

**Mock-up:** `10-command-palette-light.webp`.

## Build

**Palette**
- `⌘K` searches tables, collections, columns, functions, saved queries, history, connections and open tabs together. `>` limits it to commands.
- Every app action is a command and shows its shortcut. The list holds what the menu bar offers and what acts on a selection, as far as it applies to what had the keyboard.
- How well the name fits comes first. Among equals: results from the current connection, then recent, then the rest. A table is worth more than its columns.
- Connections that are closed are searched from the last saved catalog, without connecting. The names are saved each time a connection opens and after a run in the app that may have changed the schema, which on MongoDB is every write, up to 32 MB for each connection. Suggestions (T17) use the same answer, so the server is asked once. When that fails, the last names stay. When the connection is edited to lead to another server or database, they are forgotten. Fields of collections are not among them, because finding those takes a sample of every collection.
- `↵` opens data, `⌘↵` opens a console, `⌥↵` opens structure. `↵` on a function shows its source. On a collection, `⌘↵` opens a console on its database.
- History in the palette holds only your own runs, each text once for each connection. Only the first 200 characters of a run are searched here. The history page searches the whole text, and also what agents ran.

**Pages.** One tab each, opened from the sidebar or the palette, and not restored after a restart.
- History: search, filter by connection, agent or you, and outcome. Open puts the text in a new tab and does not run it.
- Saved queries: name, optional connection, rename, delete. They work with folders of connections: a query saved with no connection asks which one to use when more than one fits. When only one fits, it opens there. Opening runs nothing.
- A run and a saved query keep the database that the script was on, and open on it. So does an agent's run, which starts on the default of the connection that its session was opened with. Those from before that was kept open on the connection's own. The picker shows which it is, also when the server does not have it.
- `⌘S` in a console asks for a name the first time and saves over the query afterwards. The tab has the name of the query, also after a restart, and closing it asks only when its text differs from what is saved.
- Settings (`⌘,`): one page with Theme: System, Light or Dark. Saved in the store's `Settings`.

## Known limits

The names of all connections are in memory while the main window is open. Measured with ten connections and six columns for each table (release build, Apple M3 Pro):

| Tables in each connection | Added memory | Time to load all ten |
|---|---|---|
| 500 (normal) | 9 MB | 0.02 s |
| 50,000 (extreme) | 360 MB | 1.6 s |

They are read from the store when that window opens and dropped when it closes. In the extreme case the whole app then goes from 442 MB to 118 MB, and to 54 MB the next time (debug build). Right after the window opens, a search can miss names that are still being read. While it finds nothing, it says that they are loading.

## Done when

- [ ] Matches the mock-up in both themes.
- [ ] First results within 16 ms over 50,000 objects.
- [ ] Unit tests for ranking.
- [ ] Choosing Light or Dark in Settings changes every open window at once and is kept after a restart. System follows macOS.
