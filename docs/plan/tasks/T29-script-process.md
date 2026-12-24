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
- Everything the program sends is hostile. The app takes one message at a time and carries it out before it reads the next, so nothing sent after a refusal is ever read.
- On cancel, timeout, a refusal, or a stream nobody reads any more, the app kills the program. If the app dies, the program ends too, even inside a built-in that never returns.
- The program first says which build it is. The app refuses any other build than its own.
- The app bundle carries the program, signed with the app (T27).

| Limit in the app | |
|---|---|
| Time to start and say which build it is | 10 s |
| Time for the rest of a message that has begun | 5 s |
| Size of a message, and what it may take once decoded | 64 MiB |
| Nesting of a value | 100 |
| Everything a script shows | 64 MiB |
| Host objects a script holds at a time | 100,000 |
| Scripts running at a time | 32 |

Before it runs any of the script, the program closes every file it inherited except those two, reads the time zone, and sets its own limits for open files, processes and file size to 0. It cannot raise them again.

## Known limits

- macOS checks a new program the first time it starts. That took about 0.3 s, once for each version of the app. There is no warm-up.
- **The limits are not a sandbox.** A script that finds a bug in QuickJS and takes over its program cannot open files or sockets, or start other programs. It can still rename and delete your files, make folders, stop your other programs, use memory until its time is up, and reach macOS services such as the clipboard. It could ignore that the app died and stay behind. The profile below stops all of these, except the use of memory and staying behind.
- What such a script sends to the app is still only what any script may ask for, and passes the gate.
- A script whose program crashes shows what it printed until then, but not its variables. macOS may write a crash report for it.
- `TZ` is not passed on. Dates are shown in the zone the Mac is set to.

## Sandbox profile

Tried and not used yet. It is one change in `ScriptProgram::start`: start `/usr/bin/sandbox-exec -p <profile> <program>` in place of the program. If that does not start, the script must be refused with an error of its own, never run without it. Starting a script takes about 10 ms with it. `sandbox-exec` is marked as deprecated by Apple, and the format of profiles is not documented.

With it, the script and process tests of `crates/js` pass on macOS 27.3. The tests in `hostile.rs` that put a shell script in the program's place do not, because the profile stops the shell too.

```scheme
(version 1)
(deny default)
(import "dyld-support.sb")
(allow process-exec*)
(allow sysctl-read (sysctl-name "hw.pagesize_compat"))
(allow file-read* (subpath "/dev/fd"))
; The time zone
(allow file-read* (subpath "/private/var/db/timezone") (literal "/private/etc/localtime"))
(allow file-read-metadata (literal "/etc") (literal "/var"))
(allow mach-lookup (global-name "com.apple.system.notification_center"))
(allow ipc-posix-shm-read-data (ipc-posix-name "apple.shm.notification_center"))
```

## Done when

- [ ] Both scripts above end that script with an error, and the app goes on. No process is left behind.
- [ ] 100 endless scripts in a row leave no process and no busy core.
- [ ] The tests of T07 pass unchanged, including 10,000 host calls in under 1 s.
- [ ] Starting a script takes under 50 ms.
- [ ] A child that sends broken, oversized or endless messages is killed and reported as a failed script.
