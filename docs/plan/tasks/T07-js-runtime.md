# T07 JavaScript runtime

**Needs:** T01. **Owns:** `crates/js`.

## Goal

Run a script in QuickJS, safely, where the host supplies the objects. This crate must not mention MongoDB.

## Build

- `run(ScriptRequest { source, globals, time_limit, cancel })` starts an OS thread with its own QuickJS runtime and returns a stream: `Print`, `Result { label, value }`, `Finished`.
- `HostObject` trait: `class()` describes its methods; `call(HostCall { method, arguments }).await` runs one and may reply with another host object. `globals` names the objects a script starts with. The script thread blocks on the answer.
- `HostError::Throw` becomes a JavaScript error. `HostError::Stop` ends the script and cannot be caught, for a call the gate refuses.
- Value bridge between JS and core `Value`:
  - Never use `JSON.stringify` or `JSON.parse`.
  - **`undefined` anywhere inside an argument throws**, naming the path: `filter._id is undefined`. This stops `{ _id: undefined }` from matching everything.
  - Objects that would lose something on the way also throw: class instances, `Proxy`, `Map`, hidden and symbol fields, extra fields on an array or a `Date`. A `RegExp` is sent as its pattern and flags; `lastIndex` is left out, because no database has a place for it.
  - `Date` ⇄ `TimestampTz`. `ObjectId`, `NumberLong`, `NumberDecimal`, `UUID`, `BinData` are real classes with `toString`, `equals` and tidy printing. `ObjectId()` and `UUID()` make a new id, as in mongosh. With an explicit `undefined` they throw, so `ObjectId(user.missingId)` never makes one.
  - Every `Value::Int64` becomes a `NumberLong` object, as in mongosh, so an integer that a script reads and writes again keeps its type. Its `valueOf` gives a number for `+`, `-` and `<`, which rounds above 2^53. `===` with a number is false, as in mongosh. A `Value::Double` is a plain number, so a whole one is sent as an `Int32`, as in mongosh.
  - Circular objects throw. Depth limit 100.
- Host objects can be iterators, so `for (const x of cursor)` and `forEach` fetch as they go.
- The script runs exactly as written. Nothing is added to it to find out its values.
- After the run, each top-level variable declared with a value gives a `Result` labelled with its name, and then the last expression gives one labelled with its text, cut to 40 characters. tree-sitter only finds names and labels, so when it reads a script differently from QuickJS, a result is mislabelled or missing and nothing else changes.
- Variables are also shown when a script fails. They are not after a stop: cancel, a limit or a refusal. The Operations panel (T18) shows what came back until then.
- Errors carry line and column in the user's source.
- Limits, ported from `dbflux_js/src/limits.rs`: memory, stack, wall clock. Source, arguments and total output have fixed limits too. Cancel uses the QuickJS interrupt handler and also ends a host call in progress.
  - A few built-ins cannot be interrupted, such as `indexOf` on very long text. The stream still ends within 100 ms, the host objects are dropped and no host call can follow, but the thread runs until the built-in returns. At most 32 script threads may be alive; a run beyond that is refused.
- No file, network, module or timer globals. `await` on a host result works and simply returns it, so pasted async code runs.
- Port `scan.rs`: `static_scan(source, method_names)` returns `ProvenSafe` or `MayExceed`. The host passes the names of methods that change things. It is a word list, so despite its name `ProvenSafe` proves nothing: never skip `Gate::admit` because of it.

## Known limits

Left as they are, because they are rare or only change what is shown:

- A document from the host with number-like keys shows them first, in number order. Of two equal keys the last one stays. mongosh does the same.
- Running out of memory shows as `null` inside a script, so `throw null` is reported as out of memory. A script that catches it can go on within the limit.
- An error position is missing when a script throws something other than an `Error`. A script can fake it with `Error.prepareStackTrace` or an odd function name.
- The value of an expression in the middle of a script is not shown. `print` shows it, and the Operations panel shows what each database call returned.
- A variable shows what it holds at the end of the script. `undefined` is left out, and so is anything taken apart with `const { a } = …`.
- Showing `var x = 1` reads `x` once more, which runs a getter if the script defined one on `globalThis`.
- A script that puts `then` or `value` on `Object.prototype` decides what is shown for its last expression, if anything. It cannot run code by doing so.
- A label joins its lines and collapses spaces, also inside strings.
- A generator, a built-in iterator or a call site from a stack is sent as `{}` if the script replaced its prototype with a plain one. A script can send `{}` anyway.
- Until T29 runs scripts in their own process, about 50,000 chained iterator helpers (`it = it.map(…)`) overflow the stack and end the app, and a built-in that never returns keeps one thread busy until the app restarts.
- After a stop, a script gets 100 ms to end before its stream is closed.
- Parsing a script of 1 MB can use about 490 MB for a moment.
- Tracking promises that failed slows down with their number, but the time limit still applies.

## Done when

- [ ] The behaviour tests named in dbflux's `engine.rs` pass, except the two that reject `await` and cursor methods.
- [ ] Tests for `undefined` at the top, nested, in an array, and from a missing property.
- [ ] An endless loop stops within 200 ms of cancel. An allocation bomb ends the script and not the app.
- [ ] 10,000 host calls take under 1 s with an instant host.
