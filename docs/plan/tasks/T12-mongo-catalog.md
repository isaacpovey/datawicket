# T12 MongoDB catalog and sampling

**Needs:** T06. **Owns:** `crates/mongo/src/catalog/`.

## Goal

Work out a schema for data that does not declare one.

## Build

- `catalog()`: databases the user may see, collections, views, time series. Counts from `estimatedDocumentCount`, sizes from `$collStats`. A user limited to one database still gets that one.
- `describe()`: sample 1,000 documents with `$sample`, falling back to `find().limit()` when it is not allowed or takes over 5 s.
- Build fields from the sample:
  - Paths for nested documents. An array of documents adds its fields under the array's path.
  - Share of each type, how often the field is present **within its parent**, up to 5 different examples cut to 80 characters.
  - Smallest and largest for numbers and dates.
  - Stop at depth 8. An object with more than 200 different keys is a map (ids as keys), so show one `*` field.
- Indexes with definition, size and use, from `listIndexes` and `$indexStats`.
- Validator rules, if the collection has any, as constraints.
- Relations: suggest one when a field is named like a collection (`userId` to `users`), both are ObjectIds, and at least 8 of 10 sampled values exist there. Mark these as guesses.
- `browse()`: page by sort value and `_id`. The filter is relaxed JSON or mongosh syntax, read as data and never run as code (start from dbflux's `relaxed_json.rs`).
- `definition()` gives the pipeline of a view and `None` for collections.
- `completion_data()` for T19, for the collections asked for. Keep samples in memory for 10 minutes per collection.

## Done when

- [ ] Integration tests with the `activity` seed give the numbers in `05-collection-schema.webp`: `total` as double 97% and string 3%, `coupon` at 12%.
- [ ] A map-like object gives one `*` field.
- [ ] A user with only `read` on one database works, without `$indexStats`.
- [ ] Sampling a collection of 1 million documents takes under 2 s on a local server.
