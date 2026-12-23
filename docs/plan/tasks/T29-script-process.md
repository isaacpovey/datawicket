# T29 Script process

**Needs:** T07. **Owns:** `crates/js`. Its issue is #41.

## Goal

Run each MongoDB playground script in a process of its own, so that a script can be killed and can never take the app down with it. Agents may only run scripts once this is done.

QuickJS runs inside the app until then, and two kinds of script defeat its limits:

- 50,000 chained iterator helpers (`it = it.map(x => x)`) overflow the stack and abort the whole app.
- `[].concat({ length: 2 ** 53 - 1, [Symbol.isConcatSpreadable]: true })` never checks for interrupts. It keeps a processor core busy until the app restarts, and 32 of those would block every later script.

## Build

- One child process per script, started with an argument list and an empty environment. It reaches nothing but its own pipe to the app.
- Host objects, `Gate::admit` and all database work stay in the app. The child sends calls and gets values back.
- The public interface of `datawicket-js` does not change: `run`, `ScriptEvent`, `HostObject`.
- Everything the child sends is hostile: size and time limits on each message, and a call is valid only for objects that script was given.
- On cancel, timeout, or a stream nobody reads any more, kill the child. If the app dies, the child ends too.
- The app bundle carries whatever the child needs, signed with the app (T27).

## Done when

- [ ] Both scripts above end that script with an error, and the app goes on. No process is left behind.
- [ ] 100 endless scripts in a row leave no process and no busy core.
- [ ] The tests of T07 pass unchanged, including 10,000 host calls in under 1 s.
- [ ] Starting a script takes under 50 ms.
- [ ] A child that sends broken, oversized or endless messages is killed and reported as a failed script.
