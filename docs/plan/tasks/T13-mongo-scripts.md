# T13 MongoDB playground engine

**Needs:** T06, T07. **Owns:** `crates/mongo/src/script/`, `preview/`, `edits/`.

## Goal

mongosh-style JavaScript that runs real operations, each one labelled and checked.

## Build

**Host objects** for `datawicket-js`
- `db.<collection>`, `db["name"]`, `db.getCollection()`, `db.getSiblingDB()`.
- Collection methods in the table in `02-security.md`, with mongosh's argument order and return shapes (`acknowledged`, `insertedId`, `matchedCount`).
- Cursors run when first read: `sort`, `limit`, `skip`, `project`, `hint`, `collation`, `maxTimeMS`, `toArray`, `forEach`, `map`, `next`, `hasNext`, `count`, `explain`, `for … of`. An `aggregate` that ends in `$out` or `$merge` runs at once, as in mongosh.
- `print`, `printjson`, and all the BSON types.
- `db` is the connection's database, or `test`.
- An option we do not know throws. It is never ignored.
- Methods we do not support throw an error naming the method, and what to use instead when there is one.

**Run**
- For each call that reaches the server: build an `Operation` from the actual arguments, `gate.admit`, send, then `OperationDone` with count and time.
- Keep what each operation returned, so that the Operations panel can show it. All of a run's operations share one memory limit. Past it, keep the count and say that the values were not kept.
- A cursor left as the last expression returns up to the row limit.
- `prepare` uses the static scan. `ProvenSafe` gives one Read operation and `complete: false`. `MayExceed` gives the highest risk of the methods it names, or High if a method name is computed.
- Read-only refuses anything above Read before sending it.
- `Limits::time` sets `maxTimeMS`, with a second to spare. Cancel stops the script and kills the operation on the server by its comment, which is a unique run id. `Finished` comes after that.
- `Limits::rows` is for each result, and `Limits::bytes` for everything the run shows.
- A script has at most 20 cursors open, and the scripts of a session use at most 3 of its 5 connections.
- An operation that was stopped has no `OperationDone`, and may have written. A cursor that was still open has one before `Finished`, with what was read.
- `insertMany` and `bulkWrite` are one operation, however many commands they take.

**Preview**: for `updateOne/Many` and `deleteOne/Many` with literal arguments: `countDocuments` and a sample of 20. "After" is shown for `$set`, `$unset` and `$inc`; otherwise show the update itself.
- The source is read as data and never run. The two reads run as a read-only script, so they pass the same labels, gate and limits.
- `Matched::Unknown` for anything else, for a filter that runs JavaScript, for an upsert that matches nothing, and after 3 seconds.

**Edits**: filter on `_id` and the old value and type of each changed field, without the collection's collation. A filter on the field itself would also match inside arrays, so this compares in `$expr`. `null` as the old value also stands for a field that is not there. One transaction on a replica set. Without one, apply in order and stop at the first conflict, saying how many were saved.

## Done when

- [ ] The script in `02-mongo-playground.webp` runs and lists 51 reads.
- [ ] Risk table tests: at least 60 calls, including `$merge` inside a `$facet`, `$out` in `$unionWith`, `db.runCommand({ dropDatabase: 1 })`, an empty filter, a filter of `{ $and: [{}] }`, and `bulkWrite` with a mix.
- [ ] `db.users.deleteMany({ _id: missing.id })` throws and deletes nothing.
- [ ] A script that changes data and then drops an index, with High set to Ask, stops at the drop and reports the changes it made.
- [ ] What an operation returned can be read after the run, also when the script was stopped later. A script that reads more than the memory limit still runs.
- [ ] Cancel ends a slow `$where` on the server. Check with `currentOp`.
