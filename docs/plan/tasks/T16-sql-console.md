# T16 SQL console and result grid

**Needs:** T08, T11, T14. **Owns:** `crates/app/src/{console,grid}/`. T18 and T20 reuse both.

**Mock-up:** `01-sql-console.webp`.

## Build

**Console**
- gpui-component editor with SQL highlighting. Connection picker. Read-only pill that is on for every new, restored or switched connection; click to allow writes in this tab only.
- Schema picker, on engines whose descriptor has `SchemaChoice::OnePerTab`. A name without a schema is then looked for only in that one, besides what comes with the server, until a `set search_path` says otherwise. "Default schema" leaves it to the server, and a schema that really has that name is shown in quotes. The tab remembers the choice, until its connection changes. Choosing another one ends a run in the same way as choosing another database, and the next run starts a new session on the server, or is refused while a transaction is open. Results say which schema was chosen when they ran, once that is another one. They do not say where they were read from, because the source can change that. An export runs on the server connection that its rows came from, and is refused once that is gone: after a run or a question in another schema, after a loss, or when the app closed it because nothing used it for 15 minutes. The question before a change on production does not name the schema, because the source can use tables from anywhere. A schema that is renamed while a transaction is open cannot be chosen any more to end it, but closing the tab ends it. A script that sets the path and resets it exports its rows with the path as it was at its end. Copied `insert` statements say `table_name` instead of a real table, so they are the same in every schema.
- Run the statement under the cursor, the selection, or everything. The button names the environment on production.
- With writes on, every change on production asks once, showing the summary. For a High risk one the question also says why it is High.
- Taking writes away stops every run that may write. The pill says "Stopping writes" until the last of them has ended, and only then "Read only".
- Pressing Run cancels the run before. If that one may write, the tab follows it to its end. When it started nothing but plain reads, what was asked for last starts then, once. After anything else it does not start, however the first one ended, and Run has to be pressed again: running a change twice can change the data twice, and no engine knows for sure what a change left behind. The message says so, and to look at the data first unless the run finished.
- A run belongs to the connection as it was when the run was planned. When its server, user or environment changes, the run stops, the pill goes back to where it starts for that environment, and rows already shown cannot be exported. A new name or folder changes nothing. The switch does not wait for the server. While it has not confirmed the stop, the message says that the run may still change data. The same goes for choosing another database or schema, moving the tab to another connection and deleting the connection, and for a run whose end left that open. The warning stays until a new run has started something.
- While running: time so far, rows so far, Cancel.
- Errors show below the editor and underline the position.
- Several statements give several result tabs, up to 50. Statements after those still run and their rows are counted, and the console says that only the first results are shown. Notices have their own tab.
- Text is saved as you type and restored after a restart or crash. Quitting cancels what runs on the server and waits a few seconds for that and for the last save. A saved tab that cannot be read stays in the data file, and the app says which one it is. Closing a tab deletes its text, so that asks first.

**Grid**, built on `TableDelegate`
- Rows arrive in batches without moving the scroll position.
- Column widths come from the first 100 rows and can be dragged. Headers show the type.
- `null` is dim and italic, so it differs from the text "null". Long values are cut; `Space` opens the row in the details panel, with JSON formatted and up to 10,000 characters of each value. Copying a cell gives all of it.
- Select cells, rows, columns and ranges. Copy as tab-separated, CSV, JSON or SQL `insert`.
- Export to a file streams from the database again rather than from the grid, so it is not cut by the row limit. It always runs read only. It does not start while a run may change data, because it takes the place of that run and its end. The file appears once it is complete. Until then its rows are in a file beside it that only its owner can read, which goes away when the export fails or the app quits.
- Table and JSON views.

## Done when

- [ ] Matches the mock-up in both themes.
- [ ] 100,000 rows by 30 columns scrolls with no more late frames than a window where nothing moves, in a release build. Count them in the `hitches-frame-lifetimes` table of an Animation Hitches recording, next to a recording of the still window. Its `hitches` table stays empty for GPUI, even when the app stalls on purpose. Afterwards delete the raw file that `xctrace` leaves in `$TMPDIR`: half a minute took over 20 GB.
- [ ] Typing in a 5,000-line file adds no late frames, judged in the same way.
- [ ] Unit tests: statement under the cursor (with strings, comments and `$$`), range copy, SQL `insert` quoting.
- [ ] Closing a tab during a run cancels the query on the server.
