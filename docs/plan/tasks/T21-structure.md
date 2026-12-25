# T21 Structure and schema views

**Needs:** T10, T12, T16. **Owns:** `crates/app/src/structure/`.

**Mock-ups:** `04-table-structure.webp`, `05-collection-schema.webp`.

## Build

- Opens with `⌥↵` on a table, view or collection in the palette, and with `⌥↵` or a right click in the sidebar. `↵` on a function in the palette shows its source. Each object has one tab, which is not restored after a restart.
- Tables: columns, indexes, other constraints, and "Copy as SQL". An index with no scans says "Never used", with "on this server since statistics were reset on <date>" on hover, because a replica counts only its own. One that keeps values unique, or that a constraint needs, says 0 instead. Without statistics it says nothing.
- Relations panel: this table in the middle, linked tables around it, lines between key columns. Up to 12 tables, then "and 9 more". Click a table to open its structure. A search reaches the tables that are left out.
- Collections: the field table from the sample with type shares and presence bars. Details panel with smallest, largest, indexed or not. A field that is not the first one of an index says which others a query has to name too, for each index that differs in that. Hidden indexes do not count. A partial one needs its filter in the query too, and a text index a text search with the fields before the text. A field whose own name has a dot, starts with `$` or is empty counts as not indexed and gets no example query, because both would be about another field. Names that the sample merged into `*`, and fields too long to show whole, get no example query either.
- Mixed types get a warning that says what it means for queries. It is only there when a search would miss documents: `int` and `double` are compared as one type, and a search looks inside arrays. The sampler counts this for each document (T12).
- "Sample again", and a line saying how many documents were read.
- Views show their definition. Functions show their source.
- Search within the page: `⌘F` filters columns, fields, indexes, constraints and linked tables. In a definition or source, the editor finds one place after the other.
- The relations and the details of a field are in the details panel of the window, which is shown when the tab opens.
- When the connection leads to another server or database, everything from the one before goes away, with a "Reconnect" button. Nothing is asked again on its own.

**Where the mock-ups do not hold**
- The segments "Data" and "Documents", and what the button that finds the rarer type opens, are in `crates/app/src/data/` (T20).
- Types, defaults and checks read as Postgres prints them: `bigint`, `'EUR'::text`.
- A box shows only the columns that link it. Tables that need this one go wherever there is room, and every line stays between the two columns of boxes, so that none runs behind a box. The line from a key to the tables that need it crosses the lines of the keys below it: it leaves the box above them and comes back to the same side further down, so no lane avoids that.
- "Based on 1,000 documents" does not say "random", because some servers only give the first ones.
- An array does not say how many items it has, because the sample does not count them.

## Known limits

- Smallest and largest come from the sample too, not from the whole collection.
- Somebody can look up a column that links to several tables, but `↵` opens only the first one. The others are in the diagram.

## Done when

- [ ] Both match the mock-ups in both themes with the seed data.
- [ ] A table with 300 columns and 40 relations stays readable and smooth.
- [ ] Unit tests for the layout: no boxes overlap, and lines join the right rows.
