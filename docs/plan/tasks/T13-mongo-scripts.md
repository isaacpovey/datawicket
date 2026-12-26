# T13 MongoDB playground engine

**Needs:** T06, T07. **Owns:** `crates/mongo/src/script/`, `preview/`, `edits/`.

## Goal

mongosh-style JavaScript that runs real operations, each one labelled and checked.

## Build

**Host objects** for `datawicket-js`
- `db.<collection>`, `db["name"]`, `db.getCollection()`, `db.getSiblingDB()`.
- Collection methods in the table in `02-security.md`, with mongosh's argument order and return shapes (`acknowledged`, `insertedId`, `matchedCount`).
- Cursors run when first read: `sort`, `limit`, `skip`, `project`, `hint`, `collation`, `maxTimeMS`, `toArray`, `forEach`, `map`, `next`, `hasNext`, `count`, `explain`, `for … of`. An `aggregate` that ends in `$out` or `$merge` runs at once, as in mongosh.
- `print`, `printjson`, and the BSON types. A script can make every type except the two that mongosh cannot make either, `undefined` and `DBPointer`.
- `db` is the database chosen for the run, or the connection's, or `test`.
- An option we do not know throws. It is never ignored.
- Methods we do not support throw an error naming the method, and what to use instead when there is one.

**Run**
- For each call that reaches the server: build an `Operation` from the actual arguments, `gate.admit`, send, then `OperationDone` with count and time.
- Keep what each operation returned, so that the Operations panel can show it. All of a run's operations share one memory limit. Past it, keep the count and say that the values were not kept.
- A cursor left as the last expression returns up to the row limit. Without a limit on bytes its documents come in parts of 1 MiB, each once the reader took the one before.
- A last expression that only names a variable is reported once, unless a job that ran after it gave the variable another value.
- `prepare` uses the static scan. `ProvenSafe` gives one Read operation and `complete: false`. `MayExceed` gives the highest risk of the methods it names, or High if a method name is computed. After it come the changes that the script names, once each, for the question before a run. Each has the first 1 KiB of its text, and those more than 1,000 levels deep are left out. Otherwise a small script of nested calls takes gigabytes, or minutes, before anybody was asked.
- Read-only refuses anything above Read before sending it.
- `Limits::time` sets `maxTimeMS`, with a second to spare. Cancel stops the script and kills the operation on the server by its comment, which is a unique run id. `Finished` comes after that.
- `Limits::rows` is for each result, and `Limits::bytes` for all results and printed text together. What operations returned has its own limit of 64 MiB for the run. Without `Limits::bytes` it is only counted, because the run is for a file.
- A script has at most 20 cursors open, with those that its own commands opened, and those are closed before `Finished`. Cursors that nobody read yet hold no more than 64 MiB together, where each counts as its arguments, its source and 4 KiB for the rest. Names longer than the server takes (64 bytes for a database, 255 for a full collection name) are refused.
- The scripts of a session use at most 3 of its 6 connections.
- An operation that failed or was stopped has no `OperationDone`, and may have written. The exception is one that is known to have written something, such as the first of an `insertMany`'s commands: it has one, with that number. A cursor that was still open has one before `Finished`, with what was read. There is never an `OperationUndone`.
- A slow reader holds the script back, but not its end. Once a run is cancelled, events that do not fit in the channel are dropped, and `Finished` says `Cancelled`.
- `insertMany` and `bulkWrite` are one operation, however many commands they take.

**Preview**: for `updateOne/Many` and `deleteOne/Many` with literal arguments: `countDocuments` and a sample of 20. "After" is shown for `$set`, `$unset` and `$inc`; otherwise show the update itself.
- The source is read as data and never run. The two reads run as a read-only script, so they pass the same labels, gate and limits.
- `Matched::Unknown` for anything else, for a filter that runs JavaScript, for an upsert that matches nothing, for a filter or an option that we do not know or the server refuses, and when the count is not there after 3 seconds. The sample is still shown if it came in time.
- `Matched::WhenCounted` when the filter can match other documents when it runs, such as one with `$$NOW`. `02-security.md` lists what that is.
- A field that the server would refuse to change shows the update itself. That includes `_id` and what is in it, unless the value stays the same.
- The reads are refused when they would run the JavaScript of a view.

**Edits**: filter on `_id` and the old value and type of each changed field, without the collection's collation. A filter on the field itself would also match inside arrays, so this compares in `$expr`. `null` as the old value also stands for a field that is not there, as long as it could be put there. Known limit: the type of a number inside an object or array is not compared, so `{ n: 1 }` and `{ n: 1.0 }` are the same old value.
- `Replace` and `Delete` compare the whole document: its values, the types of its top-level fields and its size in bytes. So `1` and `1.0` differ, and so does an added field. Known limit: a change deep inside that keeps the value and the size goes unnoticed, such as `NumberLong(1)` to `1.0`, `0.0` to `-0.0`, or a decimal `1.0` to `1.00`.
- `Replace` refuses another `_id` before anything is sent, comparing its bytes. The old document goes along with the new one, so the server may refuse two large ones as too large for one command. Nothing is changed then.
- A field named like an operator that we do not know, such as `$a`, makes the label `High`.
- A conflict says which edit it was. One transaction on a replica set. Without one, apply in order and stop at the first conflict, saying how many were saved.

## Known limits

- A cursor that `db.runCommand` left open is closed before `Finished`, but when the read preference allows several secondaries, that request may reach another server than the one with the cursor. The cursor then ends with that server's own timeout. With `noCursorTimeout` it stays until its session expires, which is after 30 minutes without use.

## Done when

- [ ] The script in `02-mongo-playground.webp` runs and lists 51 reads.
- [ ] Risk table tests: at least 60 calls, including `$merge` inside a `$facet`, `$out` in `$unionWith`, `db.runCommand({ dropDatabase: 1 })`, an empty filter, a filter of `{ $and: [{}] }`, and `bulkWrite` with a mix.
- [ ] `db.users.deleteMany({ _id: missing.id })` throws and deletes nothing.
- [ ] A script that changes data and then drops an index, with High set to Ask, stops at the drop and reports the changes it made.
- [ ] What an operation returned can be read after the run, also when the script was stopped later. A script that reads more than the memory limit still runs.
- [ ] Cancel ends a slow `$where` on the server. Check with `currentOp`.
