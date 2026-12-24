# T19 MongoDB completion

**Needs:** T12, T18. **Owns:** `crates/app/src/complete/mongo/`.

## Build

- The popup, its keys and its cards are in `crates/app/src/complete/` since T17. This ticket adds what MongoDB suggests.
- Tree-sitter JavaScript, and a small type tracker. It is not a full type checker.
- `db.`: collections, then database methods. `db.carts.`: methods with their arguments. After `find()`: cursor methods.
- Inside a filter: field paths from the sample, with type and how often they appear. `"shipping.` completes nested paths and adds the quotes.
- Operators by position: `$gt` in a filter value, `$set` in an update, `$match` as a stage, `$sum` in a `$group`.
- After `status:` for a field with few different values: those values from the sample.
- Follow variables: `const user = db.users.findOne()` makes `user.` suggest `users` fields. Works for `findOne`, `toArray()[i]`, `next()`, `forEach`, `map` and `for … of`.
- Aggregation: after `$group`, `$project`, `$unwind` and `$lookup`, suggest the fields that exist at that stage, not the collection's.
- Warn on a field that was never seen in the sample, as a hint and not an error, with the nearest name.
- A collection with no sample yet suggests its methods straight away and fetches a sample in the background.

## Done when

- [ ] At least 60 table tests with a cursor mark, including unfinished objects and a pipeline of four stages.
- [ ] The popup in `02-mongo-playground.webp` appears for that script.
- [ ] Under 50 ms with 500 collections.
