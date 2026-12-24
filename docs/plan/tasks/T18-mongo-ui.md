# T18 MongoDB playground UI

**Needs:** T13, T16. **Owns:** `crates/app/src/playground/`.

**Mock-up:** `02-mongo-playground.webp`.

## Build

- The console from T16 with JavaScript highlighting, a database picker, and the same read-only pill, run and cancel.
- The picker adds `database` to `RunRequest`, and to `PreviewRequest`, which reads `db` in the source in the same way. The tab remembers it, until its connection changes. Choosing another one ends a run that is being prepared, asked about or running, because it was meant for the one before. The names come from the catalog when the picker opens.
- A run stops after 30 seconds, or once its values and printed text are larger than 64 MiB. A value shows its first 10,000 documents. A cursor at the end is not read further, but a list that the script made is only cut, and the script itself runs on to its end.
- Result tabs: one for each top-level variable, labelled with its name and count, and one for the last expression, unless that only names a variable that still has this value, then Output and Errors. A script that failed opens Errors, and keeps the other tabs. Output shows the first 10,000 lines.
- **Tree view**, shared with T20: virtual, expand and collapse (`→` `←`, `⌥→` for everything below), types beside values that need them, first three documents open. Copy value or document in mongosh syntax, and the path as a quoted key for a filter. There is no path to copy where it would mean another field: at and below a name that is empty, holds a `.` or starts with `$`, and for a name that the document has twice. `Space` opens the document in the details panel.
- Table view: top-level fields as columns, nested values summarised, up to 200 columns. JSON view: relaxed extended JSON, so an int32 and an int64 look the same.
- Export runs the script again, read only, and writes the value of the open tab. A script that writes cannot be exported. There is no limit on documents. A cursor at the end has none on size either: its documents go to the file as they come. What the script holds in a variable or gets from `toArray` keeps the 64 MiB. A CSV gets its columns from the first 64 MiB, and a later document with another field ends the export with an error that offers JSON or a projection. So does a document with two fields of one name, which offers JSON.
- Operations panel: each operation with collection, count and time. Repeats of a method on a collection are grouped after the first four, as "46 more findOne on users". Those that did not end are always listed, because they may have written. Clicking one shows its filter and what it returned, in the same tree view.
- A hint when the same `findOne` runs over 20 times in a loop: "Use $lookup or $in".
- Errors underline the line in the user's script.
- The question before a script on production says that only the run shows what changes, and lists the changes that the script names.

**Where the mock-up does not hold**

- There is no Format button in v1, in the SQL console neither, unless a ticket brings it.

## Done when

- [ ] Matches the mock-up in both themes, with the `activity` seed.
- [ ] A result of 10,000 documents, one of them 5 MB, scrolls smoothly.
- [ ] Unit tests for grouping operations and for the text copied from the tree.
