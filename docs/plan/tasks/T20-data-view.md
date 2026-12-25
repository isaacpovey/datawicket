# T20 Table and collection data

**Needs:** T10, T11, T12, T13, T16. T18's tree view for documents; if it is not merged, ship tables first. **Owns:** `crates/app/src/data/`.

**Mock-up:** `03-table-data.webp`.

## Build

**Browse**
- Uses `Session::browse`, 200 at a time, more as you scroll. This view never builds a query itself.
- Filter box takes a SQL condition or a MongoDB filter, with the completion from T17 and T19.
- Click a header to sort. Sorting a large table on a column with no index warns first.
- Count: estimate at once, exact on request. An exact count belongs to the filter of the rows on screen, and a save or a refresh drops it.
- Right click a cell to filter by its value, or leave it out.
- Foreign keys are links. The details panel shows linked rows in both directions with counts, loaded when the panel opens.
- `⌘`-click on a table in the console opens this view, as do `↵` in the palette and a click in the sidebar. A table has one tab for each connection.
- A refresh keeps the row selected, found by its primary key. Without one, or when the row is gone, nothing is selected. After another filter or sort nothing is selected either.
- Without a sort, the newest rows come first, and the sort button says so. What has no order is "Unsorted". The engine says which it is with each page (`Page::order_at_first`). Where the engine cannot ask for the next page (views, time series, foreign tables), the view says that only the first 200 are shown.
- "Open as query" makes a console tab from `browse_source`, in the order of the rows on screen. Of a key with several columns it names only the first.
- The tab of a table has the segments Data and Structure, and that of a collection Documents, Schema and Indexes. `ObjectTab` in `crates/app/src/data/tab.rs` holds this view and the `Structure` of T21 side by side, and neither knows the other.
- The warning about mixed types in the schema gets a button that opens the documents with the rarer type, such as "Find the string values". `Warning::mixed` has those types, named so that `$type` takes them, except that `string` stands for `symbol` too. `SchemaField::path` is the field. `Field::path_kind` says when it stands for many names, and no query can look for that.

**Edit**
- `↵` edits in place with an editor for the type: enum picker, date, boolean, JSON with checking, text. `⌥⌫` sets null.
- Leaving an editor with a click elsewhere takes what was typed. What is not a value of the type stays open and says why, and so does a document with another `_id`. A list in a document is written as in the shell, because its items can have different types. A list that would come back different from its text is not opened.
- Add, copy and delete rows. Documents are edited in the tree, or whole as text.
- Changed cells are amber, new rows green, deleted rows struck through. The save bar lists the statements from `plan_edits`, and says how many it leaves out. Only what it lists is saved, so Save waits until the statements for the last change are there.
- Save runs through the same gate. Production needs writes turned on for the tab. The question before a save goes away when they are turned off again or the connection changes.
- `EditConflict` shows the current value next to yours and lets you pick. Fields that only the other person changed are taken over, also inside a document. A field that you added goes behind the one it followed. A list that got longer or shorter counts as one value, and so does a document when the order of its fields cannot be kept.
- After a save the rows on screen are read again, also when another filter failed before. Saved rows that no longer meet the filter are gone, and a message says so.
- When the connection is lost during a save, the changes stay, and a message says that the server may have saved them.
- Leaving with unsaved changes asks: another filter or sort, a refresh, closing the tab or the window, and quitting. Quitting asks about rows only, because the text of a console comes back. Undo works until you save.
- Tables with no key say why they cannot be edited.

## Done when

- [ ] Matches the mock-up in both themes. The same view works for `carts`.
- [ ] Paging a table of 10 million rows stays under 100 ms a page.
- [ ] Integration tests: edit, conflict, null, enum, nested document field, and a row that no longer matches the filter after saving.
- [ ] Rows added while you scroll do not repeat or skip others.
