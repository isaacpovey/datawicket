# T29 Script process

**Needs:** T07. **Owns:** `crates/js`. Its issue is #41.

## Goal

Run each MongoDB playground script in a process of its own, so that a script can be killed and can never take the app down with it. Agents may only run scripts once this is done.

While QuickJS ran inside the app, two kinds of script defeated its limits:

- 50,000 chained iterator helpers (`it = it.map(x => x)`) overflowed the stack and aborted the whole app.
- `[].concat({ length: 2 ** 53 - 1, [Symbol.isConcatSpreadable]: true })` never checks for interrupts. It kept a processor core busy until the app restarted, and 32 of those blocked every later script.

## Build

- `datawicket-script`, a program of its own in `crates/js`. It is not the app started a second time, because the Keychain opens for the app's signature.
- One of them per script, started with an empty environment. It has a socket to the app, and a pipe that only tells it when the app is gone.
- Host objects, `Gate::admit` and all database work stay in the app. The program sends calls and gets values back. It knows host objects by number only.
- The public interface stays `run`, `ScriptEvent` and `HostObject`. `ScriptError::NotStarted` is new, so a broken installation does not look like a broken script.
- Everything the program sends is hostile. The app takes one message at a time and carries it out before it reads the next, so nothing sent after a refusal is ever carried out.
- On cancel, timeout, a refusal, or a stream nobody reads any more, the app kills the program. If the app dies, the program ends too, even inside a built-in that never returns.
- The program first says which source of `crates/js` it was built from. The app refuses one that differs from its own. That covers how the two talk to each other, which is all in that crate. A program that differs only in another crate is not refused.
- The app bundle carries the program, signed with the app (T27).

| Limit in the app | |
|---|---|
| Time to start and say which build it is | 10 s |
| Time for the rest of a message that has begun | 5 s |
| Size of a message | 64 MiB and 1 KiB |
| What a message may take once decoded | 64 MiB |
| Nesting of a value | 100 |
| Everything a script shows | 64 MiB |
| Host objects a script holds at a time | 100,000 |
| Scripts running at a time | 32 |

Before it runs any of the script, the program reads the time zone and closes every file it inherited except three: the pipe, the socket and `/dev/null` as standard error. Two layers then hold a script that finds a bug in QuickJS and takes over its program:

| | App Sandbox | Limits of the process |
|---|---|---|
| Comes from | The program's signature, before `main` | The program itself, right before the script |
| In | Signed builds | Every build |
| Rename or delete files, make folders, signal other programs | Refused | **Allowed** |
| Reach macOS services such as the clipboard | **Allowed** | **Allowed** |
| Read your files, use the network | Refused | Refused: it can open nothing |
| Read some system files, start programs | **Allowed** | Refused |

- The sandbox needs the bundle id in `sandbox/Info.plist`, which `build.rs` puts into the program, and a signature with `sandbox/entitlements.plist`. An ad hoc signature is enough. macOS makes a folder for it in `~/Library/Containers`.
- What cargo builds has no such signature, so it runs with the limits only.
- **A release never runs that way.** The program first asks the system whether the app exists, which only the sandbox refuses, and tells the app the answer. A release build of the app runs no script without a yes, and says `StartError::NotSandboxed`.

## Known limits

- macOS checks a new program the first time it starts. That took 0.3 to 0.4 s, once for each version of the app. There is no warm-up.
- **Neither layer keeps a script that takes over its program from macOS services that a sandboxed app may use, such as the clipboard.** It can send what it finds nowhere but to the app, as output or in a call that passes the gate.
- Such a script can also use memory until its time is up. It could ignore that the app died and stay behind, with nothing to reach.
- What such a script sends to the app is still only what any script may ask for, and passes the gate.
- A script whose program crashes shows what it printed until then, but not its variables. macOS may write a crash report for it.
- `TZ` is not passed on. Dates are shown in the zone the Mac is set to.

## Done when

- [ ] Both scripts above end that script with an error, and the app goes on. No process is left behind.
- [ ] 100 endless scripts in a row leave no process and no busy core.
- [ ] The tests of T07 pass unchanged, including 10,000 host calls in under 1 s. They took 0.2 s on an idle Mac in a release build. The test allows 5 s, because it also runs in debug builds on busy machines.
- [ ] Starting a script takes under 50 ms.
- [ ] A child that sends broken, oversized or endless messages is killed and reported as a failed script.
