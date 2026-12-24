# T20 Table and collection data

**Needs:** T10, T11, T12, T13, T16. T18's tree view for documents; if it is not merged, ship tables first. **Owns:** `crates/app/src/data/`.

**Mock-up:** `03-table-data.webp`.

## Build

**Browse**
- Uses `Session::browse`, 200 at a time, more as you scroll. This view never builds a query itself.
- Filter box takes a SQL condition or a MongoDB filter, with the completion from T17 and T19.
- Click a header to sort. Sorting a large table on a column with no index warns first.
- Count: estimate at once, exact on request.
- Right click a cell to filter by its value, or leave it out.
- Foreign keys are links. The details panel shows linked rows in both directions with counts, loaded when the panel opens.
- `⌘`-click on a table in the console opens this view. T17 opens a query tab instead (`OpenQuery` in `crates/app/src/console/open_table.rs`).
- "Open as query" makes a console tab from `browse_source`.
- The tab of a table has the segments Data and Structure, and that of a collection Documents, Schema and Indexes. T21 (`crates/app/src/structure/`) has all but the first one of each.
- The warning about mixed types in the schema gets a button that opens the documents with the rarer type, such as "Find the string values". `Warning::mixed` has those types, named so that `$type` takes them, except that `string` stands for `symbol` too. `SchemaField::path` is the field. `Field::path_kind` says when it stands for many names, and no query can look for that.

**Edit**
- `↵` edits in place with an editor for the type: enum picker, date, boolean, JSON with checking, text. `⌥⌫` sets null.
- Add, copy and delete rows. Documents are edited in the tree, or whole as text.
- Changed cells are amber, new rows green, deleted rows struck through. The save bar lists the statements from `plan_edits`.
- Save runs through the same gate. Production needs writes turned on for the tab.
- `EditConflict` shows the current value next to yours and lets you pick.
- Leaving with unsaved changes asks. Undo works until you save.
- Tables with no key say why they cannot be edited.

## Done when

- [ ] Matches the mock-up in both themes. The same view works for `carts`.
- [ ] Paging a table of 10 million rows stays under 100 ms a page.
- [ ] Integration tests: edit, conflict, null, enum, nested document field, and a row that no longer matches the filter after saving.
- [ ] Rows added while you scroll do not repeat or skip others.
