# T16 SQL console and result grid

**Needs:** T08, T14. **Owns:** `crates/app/src/{console,grid}/`. T18 and T20 reuse both.

**Mock-up:** `01-sql-console.webp`.

## Build

**Console**
- gpui-component editor with SQL highlighting. Connection and schema pickers. Read-only pill that is on for production; click to allow writes in this tab only.
- Run the statement under the cursor, the selection, or everything. The button names the environment on production.
- With writes on, a High risk statement on production asks once, showing the summary.
- While running: time so far, rows so far, Cancel.
- Errors show below the editor and underline the position.
- Several statements give several result tabs. Notices have their own tab.
- Text is saved as you type and restored after a restart or crash.

**Grid**, built on `TableDelegate`
- Rows arrive in batches without moving the scroll position.
- Column widths come from the first 100 rows and can be dragged. Headers show the type.
- `null` is dim and italic, so it differs from the text "null". Long values are cut; `Space` opens the full row in the details panel, with JSON formatted.
- Select cells, rows, columns and ranges. Copy as tab-separated, CSV, JSON or SQL `insert`.
- Export to a file streams from the database again rather than from the grid, so it is not cut by the row limit.
- Table and JSON views.

## Done when

- [ ] Matches the mock-up in both themes.
- [ ] 100,000 rows by 30 columns scrolls with no dropped frames in a release build. Attach the Instruments summary.
- [ ] Typing in a 5,000-line file drops no frames.
- [ ] Unit tests: statement under the cursor (with strings, comments and `$$`), range copy, SQL `insert` quoting.
- [ ] Closing a tab during a run cancels the query on the server.
