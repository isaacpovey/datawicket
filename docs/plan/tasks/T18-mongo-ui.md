# T18 MongoDB playground UI

**Needs:** T13, T16. **Owns:** `crates/app/src/playground/`.

**Mock-up:** `02-mongo-playground.webp`.

## Build

- The console from T16 with JavaScript highlighting, a database picker, and the same read-only pill, run and cancel.
- The picker adds `database` to `RunRequest`, and to `PreviewRequest`, which reads `db` in the source in the same way.
- Result tabs: one for each top-level variable, labelled with its name and count, and one for the last expression, then Output and Errors.
- **Tree view**, shared with T20: virtual, expand and collapse (`→` `←`, `⌥→` for everything below), types beside values that need them, first three documents open. Copy value, path or document in mongosh syntax. `Space` opens the document in the details panel.
- Table view: top-level fields as columns, nested values summarised. JSON view: extended JSON.
- Operations panel: each operation with collection, count and time. Repeats are grouped as "46 more findOne on users". Clicking one shows its filter and what it returned, in the same tree view.
- A hint when the same `findOne` runs over 20 times in a loop: "Use $lookup or $in".
- Errors underline the line in the user's script.

## Done when

- [ ] Matches the mock-up in both themes, with the `activity` seed.
- [ ] A result of 10,000 documents, one of them 5 MB, scrolls smoothly.
- [ ] Unit tests for grouping operations and for the text copied from the tree.
