# T13 MongoDB playground engine

**Needs:** T06, T07. **Owns:** `crates/mongo/src/script/`, `preview/`, `edits/`.

## Goal

mongosh-style JavaScript that runs real operations, each one labelled and checked.

## Build

**Host objects** for `datawicket-js`
- `db.<collection>`, `db["name"]`, `db.getCollection()`, `db.getSiblingDB()`.
- Collection methods in the table in `02-security.md`, with mongosh's argument order and return shapes (`acknowledged`, `insertedId`, `matchedCount`).
- Cursors run when first read: `sort`, `limit`, `skip`, `project`, `hint`, `collation`, `maxTimeMS`, `toArray`, `forEach`, `map`, `next`, `hasNext`, `count`, `explain`, `for … of`.
- `print`, `printjson`, and all the BSON types.
- Methods we do not support throw an error naming the method, and what to use instead when there is one.

**Run**
- For each call that reaches the server: build an `Operation` from the actual arguments, `gate.admit`, send, then `OperationDone` with count and time.
- Keep what each operation returned, so that the Operations panel can show it. All of a run's operations share one memory limit. Past it, keep the count and say that the values were not kept.
- A cursor left as the last expression returns up to the row limit.
- `prepare` uses the static scan. `ProvenSafe` gives one Read operation and `complete: false`. `MayExceed` gives the highest risk of the methods it names, or High if a method name is computed.
- Read-only refuses anything above Read before sending it.
- `Limits::time` sets `maxTimeMS`. Cancel stops the script and kills the operation on the server by its comment, which is a unique run id.

**Preview**: for `updateOne/Many` and `deleteOne/Many` with literal arguments: `countDocuments` and a sample of 20. "After" is shown for `$set`, `$unset` and `$inc`; otherwise show the update itself.

**Edits**: filter on `_id` and the old value of each changed field. One transaction on a replica set. Without one, apply in order and stop at the first conflict, saying how many were saved.

## Done when

- [ ] The script in `02-mongo-playground.webp` runs and lists 51 reads.
- [ ] Risk table tests: at least 60 calls, including `$merge` inside a `$facet`, `$out` in `$unionWith`, `db.runCommand({ dropDatabase: 1 })`, an empty filter, a filter of `{ $and: [{}] }`, and `bulkWrite` with a mix.
- [ ] `db.users.deleteMany({ _id: missing.id })` throws and deletes nothing.
- [ ] A script that changes data and then drops an index, with High set to Ask, stops at the drop and reports the changes it made.
- [ ] What an operation returned can be read after the run, also when the script was stopped later. A script that reads more than the memory limit still runs.
- [ ] Cancel ends a slow `$where` on the server. Check with `currentOp`.
