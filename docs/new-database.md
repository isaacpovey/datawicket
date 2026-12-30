# Adding a database type

A database type is one crate that implements two traits, `Engine` and `Session`, from [`crates/core/src/engine.rs`](../crates/core/src/engine.rs). The app, the approvals and the agents work through these and do not know which engine they talk to. Exceptions are [listed below](#what-is-written-for-postgres-or-mongodb).

Open a [GitHub issue](https://github.com/isaacpovey/datawicket/issues) before you start, so that we can agree on the scope. Read the [architecture](architecture.md) and the part of [the security design](security-design.md) about labels and fixed commands.

## Steps

1. Make `crates/<name>`, a crate called `datawicket-<name>`. It depends on `datawicket-core` and not on the app, the runtime or another engine. [`crates/postgres`](../crates/postgres) is the example for SQL, [`crates/mongo`](../crates/mongo) for documents and scripts.
2. Implement `Engine` and `Session`.
3. Label every operation, with a table of tests.
4. Add the logo: a file in `crates/ui/assets/logos`, a colour, and a variant of `Logo` in [`crates/ui/src/icon.rs`](../crates/ui/src/icon.rs).
5. Add the crate to `Cargo.toml` and `crates/app/Cargo.toml`, and the engine to `engines()` in [`crates/app/src/connections.rs`](../crates/app/src/connections.rs). A test there fails if the logo is missing.
6. Add the crate to the table in [architecture.md](architecture.md#crates) and to the integration tests in [`ci.yml`](../.github/workflows/ci.yml).
7. Run `packaging/licences.sh`, because the list of dependencies has changed.

## `Engine`

| Method | What to know |
|---|---|
| `descriptor` | What the interface asks instead of the engine's name: language, URL schemes, port, ways to sign in, routes, whether results are rows or documents, and whether a query can choose its database or its schema. The `id` is saved with each connection, so it can never change |
| `parse_url` | Turns a pasted URL into fields. Return the password on its own, never among the options, which are saved as plain text |
| `validate` | Refuses combinations that cannot work or are not safe, such as AWS IAM without a checked certificate |
| `statements` | Where each statement starts and ends, also for those with mistakes in them. A script is one range |
| `connect` | Opens a session. Check the saved connection again here. Dial `request.dial` when it is set, because that is the tunnel, but check the certificate against the real host |

Ask `Credentials` for the password or AWS keys each time a socket signs in, and do not keep them. AWS tokens expire after minutes.

## `Session`

One session belongs to one owner: you, or one agent. Runs in the same tab share a server connection.

| Methods | What to know |
|---|---|
| `server`, `catalog`, `describe`, `definition`, `completion_data` | What the sidebar, the structure page and completion show. Use fixed commands with bound parameters |
| `browse`, `browse_source`, `count`, `filter_source` | Pages of a table, and the same as text. These get no gate. The filter is typed by a person, so label it yourself and send only what is a Read |
| `prepare` | The operations in a source, with their labels, without running it. Set `complete` to `false` if a script decides as it goes |
| `run` | Runs a source and streams events |
| `preview` | Counts and samples what a change would touch. It never changes data, and it asks the gate before each query. Say `Unknown` rather than give a number that can be wrong |
| `plan_edits`, `apply_edits` | Turns edits of rows into statements that a person can read, and runs them. Fail with `EditConflict` when a row has changed since it was read |
| `close_tab`, `close` | End server connections, and with them open transactions |

### Rules for `run`

- Call `gate.admit(&operation)` right before you send each operation. If it refuses, send nothing more. Only [fixed commands](security-design.md#fixed-commands) may skip this.
- Send `RunEvent::Started` after an operation is admitted and before you ask about the next. `RunEvent::Finished` is always the last event, also after an error.
- When `read_only` is set, let the server enforce it if it can. If it cannot, refuse everything above `Risk::Read` yourself.
- Stop at the limits for rows, bytes and time, and when `cancel` fires. Stop the work on the server too, not only the waiting.
- Send rows as they arrive, through a bounded channel. Do not collect a result first.

## Labels

An `Operation` has a `Risk` and a set of `Trait`s, in [`crates/core/src/operation.rs`](../crates/core/src/operation.rs). The levels, approvals and temporary access follow from these, with no code of yours. **A label that is too low is a security hole.**

- Use the parser of the database if there is one. Do not look for keywords in the text.
- Anything you do not understand is `Risk::High` with `NotUnderstood`.
- Dropping a database is `DropsDatabase`, which agents are always denied.
- An update or delete that reaches everything is `Risk::High` with `NoFilter`.
- If something can do more than its text says, such as a function or a trigger, add `HiddenEffects`.
- Label at the last moment, from what is about to be sent. The meaning of a name can change.

Do not add a trait, an access rule or a setting for one database.

## Errors

Return the variant of `EngineError` that says what happened, because the app offers a way out for some of them, such as signing in to AWS. `Driver` is for messages that are only shown. An agent may read the text of `Unsupported`, so do not name a host, user or file in it.

## What is written for Postgres or MongoDB

`Language` has two values, `Sql` and `JavaScript`. Each stands for more than the language, so a database that differs needs work in these places:

| Where | What it assumes |
|---|---|
| `crates/app/src/complete/sql` | Keywords, and names quoted as in Postgres |
| `crates/app/src/complete/mongo` | JavaScript means `mongosh`, with `db` and MongoDB's operators |
| `crates/app/src/data/typed.rs` | JSON typed into a cell is checked by Postgres's rules, and documents are typed as in `mongosh` |
| `crates/app/src/structure`, `tree`, `playground` | Documents are shown and copied as `mongosh` text or as MongoDB's extended JSON |
| `crates/runtime/src/mcp` | Agents get documents as extended JSON. The descriptions of the tools name each database, and the hint about an unknown name reads it as Postgres or SQL Server does |

A new language needs a new value of `Language`. The compiler then shows every place that has to decide about it.

## Tests

- Test against real servers with `testcontainers`, behind a feature called `integration`, with a memory limit on each container. Cover the oldest and the newest version that you support.
- Keep labels in one table: source in, risk and traits out. See [`crates/postgres/src/integration/labels.txt`](../crates/postgres/src/integration/labels.txt).
- Test the unpleasant cases too: cancelling, a lost connection, a result larger than memory, a server that sends nonsense.

How to run them is in [CONTRIBUTING.md](../CONTRIBUTING.md).
