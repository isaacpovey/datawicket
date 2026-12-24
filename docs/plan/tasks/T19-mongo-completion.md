# T19 MongoDB completion

**Needs:** T12, T18. **Owns:** `crates/app/src/complete/mongo/`.

## Build

- The popup, its keys and its cards are in `crates/app/src/complete/` since T17. This ticket adds what MongoDB suggests.
- Tree-sitter JavaScript, and a small type tracker. It is not a full type checker: it says nothing about what it does not know, such as a function that somebody wrote or a variable that is assigned twice.
- The text in front of the cursor is closed and parsed, so that half a script works. Nothing is suggested further than 256 KiB into a script, nor for the names of variables and options.
- `db` is the database that the console starts a run in. `db.getSiblingDB("x")` names another.
- The methods come from the script engine itself, so only the ones that work are suggested.
- `db.`: collections, then database methods. `db.carts.`: methods with their arguments. After `find()`: cursor methods.
- Inside a filter: field paths from the sample, with type and how often they appear. `"shipping.` completes nested paths and adds the quotes. A name that holds a dot or starts with `$` has no path, so it is not offered as one.
- Operators by position: `$gt` in a filter value, `$set` in an update, `$match` as a stage, `$sum` in a `$group`.
- After `status:` for a field with few different values: those values from the sample. The sample keeps five for each field, so these are the fields with four at most.
- Follow variables: `const user = db.users.findOne()` makes `user.` suggest `users` fields. Works for `findOne`, `toArray()[i]`, `next()`, `forEach`, `map` and `for … of`.
- Aggregation: after `$group`, `$project`, `$unwind` and `$lookup`, suggest the fields that exist at that stage, not the collection's. After a stage that is not followed, such as `$bucket`, none.
- Warn on a field that was never seen in the sample, as a hint and not an error, with the nearest name. Half a second after the last edit, and only in a script that parses. Never with fewer than 100 sampled documents, nor for a name that the script writes itself.
- A collection with no sample yet suggests its methods straight away and fetches a sample in the background, on an open connection only. The app asks for each once in ten minutes, four at a time and 100 at most. A run that changed something drops them, and each is asked for again when it is next needed. The session still answers from its own sample then, so a field that a run just added can take ten minutes to be known.
- No card beside the list, as in the mock-up. Its foot says which sample the fields are from.

## Done when

- [ ] At least 60 table tests with a cursor mark, including unfinished objects and a pipeline of four stages.
- [ ] The popup in `02-mongo-playground.webp` appears for that script.
- [ ] Under 50 ms with 500 collections.
