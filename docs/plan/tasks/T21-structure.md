# T21 Structure and schema views

**Needs:** T10, T12, T16. **Owns:** `crates/app/src/structure/`.

**Mock-ups:** `04-table-structure.webp`, `05-collection-schema.webp`.

## Build

- Tables: columns, indexes, other constraints, and "Copy as SQL". An index with no scans says "Never used", with "since statistics were reset on <date>" on hover.
- Relations panel: this table in the middle, linked tables around it, lines between key columns. Up to 12 tables, then "and 9 more". Click a table to open it.
- Collections: the field table from the sample with type shares and presence bars. `presence` counts within the parent, and the mock-up shows the share of all documents, so multiply along the path. Details panel with smallest, largest, indexed or not. `Index` in `core` needs a list of its fields for "indexed or not".
- Mixed types get a warning that says what it means for queries, and a button that opens the documents with the rarer type.
- "Sample again", and a line saying how many documents were read.
- Views show their definition. Functions show their source.
- Search within the page.

## Done when

- [ ] Both match the mock-ups in both themes with the seed data.
- [ ] A table with 300 columns and 40 relations stays readable and smooth.
- [ ] Unit tests for the layout: no boxes overlap, and lines join the right rows.
