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
  - Objects that would lose fields on the way also throw: class instances, `Proxy`, `Map`, hidden and symbol fields.
  - `Date` ⇄ `TimestampTz`. `ObjectId`, `NumberLong`, `NumberDecimal`, `UUID`, `BinData` are real classes with `toString`, `equals` and tidy printing.
  - A `Value::Int64` too large for a JS number becomes a `NumberLong` object, not a rounded number.
  - Circular objects throw. Depth limit 100.
- Host objects can be iterators, so `for (const x of cursor)` and `forEach` fetch as they go.
- Each top-level expression statement gives a `Result`. Its label is the variable name for `const stale = …`, else the source text cut to 40 characters.
- Errors carry line and column in the user's source.
- Limits, ported from `dbflux_js/src/limits.rs`: memory, stack, wall clock. Source, arguments and total output have fixed limits too. Cancel uses the QuickJS interrupt handler and also ends a host call in progress.
  - A few built-ins cannot be interrupted, such as `indexOf` on very long text. The stream still ends within 100 ms and no host call can follow, but the thread runs until the built-in returns.
- No file, network, module or timer globals. `await` on a host result works and simply returns it, so pasted async code runs.
- Port `scan.rs`: `static_scan(source, method_names)` returns `ProvenSafe` or `MayExceed`. The host passes the names of methods that change things.

## Done when

- [ ] The behaviour tests named in dbflux's `engine.rs` pass, except the two that reject `await` and cursor methods.
- [ ] Tests for `undefined` at the top, nested, in an array, and from a missing property.
- [ ] An endless loop stops within 200 ms of cancel. An allocation bomb ends the script and not the app.
- [ ] 10,000 host calls take under 1 s with an instant host.
