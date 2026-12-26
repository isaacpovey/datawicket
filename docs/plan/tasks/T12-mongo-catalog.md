# T12 MongoDB catalog and sampling

**Needs:** T06. **Owns:** `crates/mongo/src/catalog/`.

## Goal

Work out a schema for data that does not declare one.

## Build

- `catalog()`: databases the user may see, collections, views, time series. Counts from `estimatedDocumentCount`, sizes from `$collStats`, as documents plus indexes on disk. The server would run a view or read a whole time series to count it, so those have no count. `admin`, `config`, `local` and `system.*` are left out. A user limited to one database still gets that one.
- `describe()`: sample 1,000 documents with `$sample`, falling back to `find().limit()` when it is not allowed or takes over 5 s. It always takes a new sample, which is how "Sample again" works.
- Build fields from the sample:
  - Paths for nested documents. An array of documents adds its fields under the array's path.
  - Share of each type, how many of the **sampled documents** have the field, up to 5 different examples cut to 80 characters.
  - A document counts once, however many items of an array have the field.
  - Which types a search for the most common one misses, and in how many documents. A document with both in one array is not missed.
  - Smallest and largest for numbers and dates. In the server's order, so a number of any type comes before a date.
  - Stop at depth 8. An object with more than 200 different keys is a map (ids as keys), so show one `*` field, and mark it and what is inside it, because no query can name it. This does not apply to whole documents.
- Indexes with definition, size and use, from `listIndexes` and `$indexStats`. Also whether queries use it, whether it is partial, the real fields of a text index, and what a wildcard leaves out. Without the right to list them it says so, instead of that there are none.
- Validator rules, if the collection has any, as constraints.
- Relations: suggest one when a field is named like a collection (`userId` to `users`), both are ObjectIds, and at least 8 of 10 sampled values exist there. Mark these as guesses.
- `browse()`: page by sort value and `_id`. The filter is relaxed JSON or mongosh syntax, read as data and never run as code. dbflux's `relaxed_json.rs` rewrites text until a JSON parser takes it, so it cannot refuse a call or a repeated field. Only its test cases are used. A view or time series has no `_id` to count on, so it shows the first page only. The server works out the value to sort by, with its own rules for arrays and missing fields, and sends it after each document as a result of its own. Together they could be over the server's 16 MB for one result.
- `count()`: the exact number of documents, for a filter that `browse()` takes. It passes the same checks and has the same 30 seconds.
- `filter_source()` writes a filter for `browse()` from fields and values, or from the types a field should have. "Is not" keeps documents without the field. A field that no path can name, such as `a.b`, is refused, and so is a value that does not read back as itself.
- Views: the server runs JavaScript in a view's pipeline without a time limit. So before a view is browsed or sampled, read its pipeline and those of every view it leads to. With JavaScript, or when a pipeline cannot be read, browsing it is a `Change` with `HiddenEffects`, and it shows no fields.
- `definition()` gives the pipeline of a view and `None` for collections.
- `completion_data()` for T19, for the collections asked for. Keep samples in memory for 10 minutes per collection, 64 MiB in total. That limit counts an estimate for each sample, not what the allocator gives it.

## Known limits

- Sorting by a field other than `_id` sorts every document that the filter finds, for each page, unless there is no filter and an index has the order of the field. An index does not help through `mongos`, for a field inside the `_id`, for a path with a number in it, or for a page that starts after a value that is an array, `undefined` or larger than 1 MB. The same goes for a page that has such a value at its edge, also the first one.
- With an index, a page on which a value of millions of documents ends still reads them all, unless there is an index on the field and then `_id`. The page takes seconds then. So does the one on which such a value starts, when documents with other values come before it in the order of the `_id`.
- With an index, a document can show up twice until the next reload, when its value changes while a page is read, or when it gives the index its first array then.
- Sorting by `a.0` finds a field named `0`, but not the first item of an array, unlike `sort()` in a script.
- MongoDB 6 refuses to sort by a field inside the `_id` when an `_id` is larger than about 12 MB.
- `browse_source()` cannot ask the server, so it does not know a time series from any other collection. Without a sort it gives a script without one. A page says what it is sorted by at first, and "Open as query" passes that on.
- Someone can replace a collection or view between the check for JavaScript and the read.
- The driver takes the largest message it reads from what the server says about itself. So a hostile server can make it read more than 48 MB, 300 MB for example, before our own limits apply.
- A document is decoded without a pause. One of 16 MB can take over a second.

## Done when

- [ ] Integration tests with the `activity` seed give the numbers in `05-collection-schema.webp`: `total` as double 97% and string 3%, `coupon` at 12%.
- [ ] A map-like object gives one `*` field.
- [ ] A user with only `read` on one database works, without `$indexStats`.
- [ ] Sampling a collection of 1 million documents takes under 2 s on a local server.
