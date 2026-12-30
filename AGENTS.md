# Rules

These rules apply to people and agents. [GitHub Issues](https://github.com/isaacpovey/datawicket/issues) is the only ticket tracker for DataWicket. Keep requirements, acceptance criteria and progress on the issue. Report vulnerabilities [privately](SECURITY.md).

DataWicket holds production credentials and decides what AI agents may run. When two rules pull apart: **security, then correctness, then readability, then performance**, except on the hot paths listed below, where performance has a budget.

## No slop

Write the smallest change that fully solves the issue. Every line must earn its place. Do not write:

- Comments that repeat the code, narrate a change, or divide a file into sections
- Functions that only forward to another function, or helpers used once that make the caller harder to read
- Checks for states the types already rule out
- Fallbacks, retries, options or parameters nobody asked for
- Defaults that hide a failure, such as `unwrap_or_default()` on a `Result`
- A second version of something that exists. Search before you write
- Traits with one implementation, unless they mark a crate boundary or let a test replace I/O
- Vague names: `data`, `info`, `process`, `handle_thing`, `utils`, `helpers`
- Dead code, commented-out code, or a `TODO` without an issue number
- Tests that only prove a mock was called or repeat the implementation

If you notice something else worth fixing, open an issue. Do not widen the PR.

## Functions

- One job, at one level of detail. Aim for under 25 lines; clippy stops at 50.
- The name says what it returns or does. If you need "and", split it.
- Dependencies live in a struct made once. A call takes only its arguments. More than one argument means a named struct:

  ```rust
  pub struct RdsTokens { profiles: AwsProfiles }

  impl RdsTokens {
      pub fn sign(&self, request: TokenRequest) -> Result<SecretString, AwsError> { … }
  }
  ```

- No `bool` parameters. Use an enum, so the call site reads as a sentence.

## Functional core

Decide in pure functions. Do I/O at the edges.

- Pure means the result depends only on the arguments. Pass in the time, random values and settings.
- Build new values instead of changing old ones. Prefer expressions to `let mut` followed by assignments.
- Prefer iterator chains to loops that push, while the chain still reads easily.
- Mutation inside one function is fine when it is clearer or measurably faster. Shared mutable state needs a reason.

## Control flow

Flat, not nested. Use `match` for decisions, `let … else` and `?` to leave early.

```rust
// No
if let Some(grant) = grant {
    if grant.is_active(now) {
        if risk <= grant.up_to { Effect::Allow } else { Effect::Ask }
    } else {
        Effect::Ask
    }
} else {
    Effect::Ask
}

// Yes
match grant {
    Some(grant) if grant.is_active(now) && risk <= grant.up_to => Effect::Allow,
    _ => Effect::Ask,
}
```

Name every variant when matching on `Risk`, `Effect`, `Trait` or any other enum of ours. A new variant must fail to compile until someone decides what it means.

## Types

- Make wrong states impossible. Use an enum, not two `Option`s that must agree or a struct of `bool`s.
- Parse at the edge into a type that is always valid, then stop checking.
- Wrap ids and units in newtypes. No bare `String` or `u64` ids.
- No `as` casts, `dyn Any`, or untyped JSON between our crates. Use `From` and `TryFrom`.

## Errors

- Each library crate has its own `thiserror` enum, with one variant for each failure a caller can act on. Convert to `EngineError` at the trait boundary.
- No `unwrap`, `expect`, `panic!`, `anyhow` or `Box<dyn Error>` outside tests.
- No catch-all `Other(String)`. `EngineError::Driver` is the one exception, for driver messages that are only shown. Never match on error text.
- Handle an error or return it. Never drop it. `let _ =` on a `Result` needs a comment saying why.
- Messages say what failed in plain words, with no secrets, values or query text. The one exception is the database server's own message, which may hold values: show it to the user, never log it.

## Modules

- A crate or module does one thing, hides how, and exposes as little as possible. Default to private, then `pub(crate)`.
- Dependencies between crates follow the table in [the architecture guide](docs/architecture.md#crates). `core` and `access` do no I/O. `runtime` never depends on GPUI.
- UI code never branches on an engine id. Agents get no special path inside an engine.
- Split a file by what the code does when it nears 500 lines.
- One shared `const` for a value used in more than one file.
- A new dependency needs a reason in the PR: what it saves, who maintains it, and what it pulls in.

## Security

Read [the security design](docs/security-design.md) before touching access, identity, approvals, secrets or statement labelling.

- Every operation passes `Gate::admit` right before it is sent, including internal ones made for an agent. The one exception is a fixed command, as defined in [Fixed commands](docs/security-design.md#fixed-commands).
- When unsure how risky an operation is, label it higher. When a check cannot finish, refuse.
- Values go in as bound parameters. Quote identifiers with the engine's own function. Never build SQL from strings that came from outside.
- Secrets are `SecretString` from the moment they are read. Never derive `Debug` or `Serialize` on a type that exposes one.
- Never log query text, values, URLs or credentials. Log ids, durations and error kinds.
- Treat database contents, MCP input, socket input and child process output as hostile. Set a size and time limit on each.
- Start programs with an argument list, never through a shell.
- `unsafe` only in the platform modules of `datawicket-link` and `datawicket`. One operation per block, each with a `SAFETY` comment.

## Performance

Hot paths include typing, completion, grid scrolling, decoding rows and streaming results. Measure these targets in a release build.

| | Target |
|---|---|
| Cold start to a usable window | under 1 s |
| Typing in a 5,000-line file | no dropped frames at 120 Hz |
| Completion popup | under 50 ms after a keystroke |
| Scrolling 100,000 rows | no dropped frames |
| Background app, no windows | under 150 MB, 0% CPU when idle |
| Agent read on an Allow connection | under 100 ms on top of the query |

- Nothing blocks the UI thread: no I/O, no parsing of a whole file, no waiting on a lock.
- Rendering costs what is on screen, not what is loaded.
- Stream with bounded channels. Never collect a whole result to forward it.
- On hot paths, borrow instead of cloning, reuse buffers, and size collections up front. There, a plain loop beats an elegant chain if it measures faster.
- Elsewhere, write the clear version. Bring a measurement before making code harder to read.
- Never hold a lock across `.await`.

## Comments

The code says what. Comment only to say why, when the reason would surprise a good Rust developer: a server quirk, a security reason, a measured trade-off. Public items get a doc comment only when the name and types leave something out.

## Tests

- Test behaviour through the crate's public API. A bug fix starts with a failing test.
- Assert on values and error variants, never message text.
- Pure logic gets table tests. Statement labelling is one table: source in, risk and traits out. Every labelling bug adds a row.
- Database tests use real servers through `testcontainers`, behind the `integration` feature, with a memory limit on each container. Postgres 14 and 18, MongoDB 6 and 8, SQL Server 2017 and 2025.
- UI decisions sit in plain structs with unit tests. Check visible changes in light and dark modes.
- Run the tests for what you changed. CI runs everything.

## Before you open a PR

Use the `cargo` from rustup. Homebrew's ignores `rust-toolchain.toml`.

```sh
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test -p <crates you changed>
```

MongoDB scripts run in a program of their own, which `cargo run` and the tests of a single other crate do not build: run `cargo build -p datawicket-js` first, and again after changing `crates/js`.

1. Fix lint failures. `#[expect(…, reason = "…")]` is a last resort and will be questioned in review. Never use `#[allow]`.
2. Commit, then run the `datawicket-review` skill and fix what it finds. A model from a different vendor reviews the work: Astra 6.3 for Claude's, Opus 5.6 for Astra's.
3. End commits with `Co-Authored-By` naming the model that wrote them, so the reviewer can be chosen.
4. One issue, one PR. Branch `t05-postgres-run`, and `Closes #5` in the description.
5. Say what changed and how you checked it. Record any scope changes on the GitHub issue. Add dark and light screenshots for anything visible.
6. Never commit real host names, credentials or customer data. Use the `shop` and `activity` examples.

## Licence

GPL-3.0-or-later. Dependencies and copied code must be compatible with GPL v3: MIT, Apache-2.0, BSD, ISC and MPL-2.0 are; GPL-2.0-only, CDDL, EPL and source-available licences are not.

After changing a dependency, `NOTICE` or `licenses/`, run `packaging/licences.sh`. It writes the list that the About window shows, and CI fails when that is out of date.

Code taken from dbflux is used under MIT. Keep its entry in `NOTICE` and add a one-line header naming the source file and commit. Do not use the dbflux name or logo.
