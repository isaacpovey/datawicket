# Architecture

## Processes

```
 Claude Code ─ stdio ─ datawicket-mcp ─┐
 Codex ─────── stdio ─ datawicket-mcp ─┤ Unix socket
                                       ▼
 ┌───────────────────── DataWicket.app ──────────────────────┐
 │  UI (GPUI, main thread)                                   │
 │      │ commands / events                                  │
 │  runtime (Tokio, no GPUI)                                 │
 │      ├ broker: grants, access, approvals                  │
 │      └ connection manager ─ engines ─ tunnels ─ databases │
 │  store (SQLite)      secrets (Keychain)                   │
 └──────────────────────────┬────────────────────────────────┘
                            │ socket, one program per script
                    datawicket-script
```

- The app is the only process that holds credentials, connections and approvals.
- Closing the last window leaves it running in the menu bar. `QuitMode::Explicit` and `ActivationPolicy::Accessory` in GPUI 0.3.0 do this.
- `datawicket-mcp` is a small stdio program that agents start. It has no state and makes no decisions. If the app is not running it starts it with `open -g -b <bundle id> --args --background`, then connects.
- `datawicket-script` runs one MongoDB script and ends. It has no credentials and no connection: it asks the app for every database call. See [Scripts](security-design.md#scripts).
- `runtime` must not depend on GPUI. That keeps the option of moving it to its own process later.

## Crates

| Crate | Owns | May depend on |
|---|---|---|
| `datawicket-core` | Shared types and the `Engine`, `Session`, `Gate`, `Credentials` traits. No I/O | |
| `datawicket-access` | Turns an operation into Allow, Ask or Deny. No I/O | core |
| `datawicket-store` | SQLite: folders, connections, grants, levels, history, settings | core, access |
| `datawicket-secrets` | Keychain | core |
| `datawicket-aws` | Profiles, session state, `aws sso login`, RDS tokens, raw keys | core |
| `datawicket-tunnel` | SSH and SSM port forwarding | core, aws |
| `datawicket-js` | Runs a script in QuickJS, and the program `datawicket-script` that holds it. Knows nothing about MongoDB | core |
| `datawicket-postgres` | Postgres engine | core |
| `datawicket-mongo` | MongoDB engine | core, js |
| `datawicket-sqlserver` | SQL Server engine | core |
| `datawicket-link` | Socket protocol, peer identity | core |
| `datawicket-runtime` | Connection manager, broker, MCP tools | everything above |
| `datawicket-ui` | Theme, icons and reusable components | core, access, gpui, gpui-component |
| `datawicket` (bin) | Windows, views, menu bar, engine registry | everything |
| `datawicket-mcp` (bin and lib) | stdio to socket. The library adds DataWicket to Claude Code, Codex and Cursor, for the app and for `--install` | link, core |

Folders are `crates/<name without datawicket->`. The programs are `crates/app`, `crates/mcp-bridge` and `crates/js/src/main.rs`.

Rules:
- Only the `datawicket` binary names specific engines, in one registry function. The views of documents and the answers to agents also use the text functions of `datawicket-mongo`, because mongosh syntax and extended JSON are how we write a document of any engine.
- UI code never branches on an engine id. It asks `EngineDescriptor` (language, logo, sign-ins, routes, whether AWS IAM needs a region, whether a run gives rows or documents, whether a run can choose its database) or the data (`Rows` or `Documents`).
- `Engine::statements` reads the whole source, so the UI calls it away from its own thread.
- The engines know nothing about agents. They call `gate.admit`.

## Core types

They live in [`crates/core`](../crates/core) and [`crates/access`](../crates/access). The main ones:

| Type | Purpose |
|---|---|
| `Connection` | Target, sign-in, route, TLS, environment, folder |
| `Engine` | Descriptor, URL parsing, validation, where each statement in a source is, `connect` |
| `Session` | Catalog, describe, browse, completion data, prepare, run, preview, edits, exact counts, filters made from values |
| `AgentIdentity` | Who an agent is, as proved by macOS |
| `Operation` | One thing the database will do, with a `Risk` and facts about it |
| `Gate` | Asked before each operation is sent |
| `RunEvent` | Stream of columns, rows, documents, output, named results and timings. A large result comes in parts. For an operation of a MongoDB script, `OperationDone` also holds how many values the script got, and the values themselves until the run has kept 64 MiB |
| `Value` | One cell or field, with no loss of precision |
| `Access` | Chain of rules that decides for agents |

### Path of a query

1. `session.prepare(request)` returns the operations it can see. The request has the source and, for a person, the tab it would run in.
2. For agents, the broker decides on those before running anything.
3. `session.run` calls `gate.admit(&operation)` immediately before each operation reaches the server. Only the fixed commands in [the security design](security-design.md#fixed-commands) skip it.
4. Events go through a bounded channel (64 events, and 8 MiB of decoded rows for Postgres and SQL Server), so a slow reader slows the server cursor instead of filling memory.
5. The last event is always `Finished`. A run that was stopped does not wait for its reader, so rows can be missing. Which operations started still arrives before `Finished`, because it says whether the run may have changed data.

People and agents take the same path with different gates:

| Gate | Behaviour |
|---|---|
| `ConsoleGate` | Read-only tab: refuses anything above `Risk::Read`. Otherwise allows |
| `AgentGate` | Asks `Access` with what is saved at that moment. For an approved request, allows up to the approved risk. Never waits for a person: it refuses, and the broker asks and starts the run again |

### Sessions

`runtime` has one session per connection and owner. The owner is the person or one agent, and is part of the key, so two agents do not share a session either. All owners of a connection share its tunnel.

- Call `Connections::open(key)` before every use and do not keep the result. It is the only place that reconnects. A session that ended answers `Lost` for good.
- `open` reads the saved connection each time. Changing its target, sign-in, route or TLS, or deleting it, ends its sessions and cancels what runs in them. They are compared once more after connecting, and a change after that ends the session like any other.
- A run or an edit that may change data is announced for its connection when it starts to, after each operation and when it ends, whoever started it. The broker marks counts as out of date with that.
- Every run gets its history entry before `Finished` is sent. A run cut off by a lost connection or by quitting, or that the server did not confirm to have stopped, is saved as `Lost`, because the server may have run it. One that the engine never accepted is `Cancelled`. Quitting does not wait for the server, or for a caller whose run is not accepted yet.
- An engine cannot say whether a transaction is open. A tab where a `Risk::High` operation ran outside read-only mode counts as having one until the tab closes. MongoDB tabs never count, because they have no server connection of their own.
- When a session ends, the transactions of all its tabs are rolled back, and only the tabs that were running something get an error. So every run and question of a tab that counts as having had one there is refused with `Reconnected`, before anything is sent, until the console confirms with `Connections::was_told` that the news is on screen. `Reconnected`, `Lost`, `StopUnconfirmed` and a refused export are that news. An answer that nobody saw, because other work took its place, confirms nothing. A run that waited for the one with the news does not start, because it can be the `commit`.
- These marks belong to a connection and owner and say which session they are from, so it does not matter how the session ended, and confirming never touches the session that is open. When the settings of the connection were changed, the console starts the tab anew and says at once that a transaction may be gone.
- `Instant` stands still while the Mac sleeps. The idle limit adds the time slept, and a session that slept for more than ten seconds is checked with `server()` before its next use. Connections survive shorter sleeps, and a dead one gives `Lost` and one reconnect.

### Postgres

- Rows are read as text, with SQL `fetch` from the portal. The driver asks for binary whenever it reads a portal itself, and some types, such as `aclitem`, have no binary form.
- Each statement of a read-only run has its own read-only transaction. In a shared one, a `commit` would let the statements after it write.
- Runs in one tab take turns. One that is cancelled while it waits ends at once and is never sent.
- A session has one connection for each tab that ran something, and five others at most:

  | For | Opens | Used by |
  |---|---|---|
  | Labels for agents and previews | With the session | Everyone at once |
  | Catalog | With the first call | One call at a time |
  | Pages of tables | With the first page | One page at a time |
  | Exact counts | With the first count | One count at a time |
  | Previews and edits | With the first of them | One at a time |

  So labels wait for none of the others, the catalog does not wait for a slow page and neither does an edit, and nothing but another count waits for a count. A preview may wait for an edit, and that counts towards its 3 seconds.
- Dropping a call on one of the last four cancels its statement and closes its connection, because a late cancel could stop whatever ran there next. So does running out of time or memory, and any failed preview or edit. Closing the session does the same, once the call is polled again. The next call opens a new connection once the old one is closed, or after 15 seconds. A call that is dropped while its connection opens can leave a sixth one for a moment.
- The connection of a tab belongs to the schema that the tab chose, or to none. Right after connecting, SQL with a bound value makes that schema the whole `search_path`, because RDS Proxy refuses startup options, and `current_schema()` has to be exactly that name. So `$user`, `pg_temp` and a schema that is gone are refused. After that Postgres behaves as it always does: a `set search_path` stays until the person changes it or chooses another schema. A run in another schema closes the connection as if the tab was closed and opens a new one, so temporary tables and settings are lost. While a transaction is open the run is refused instead, and the transaction stays as it was. A tab that never chose a schema opens and sends nothing extra.
- Each server connection has an id. `Prepared` and `RunEvent::Started` say which one it was, and a run that names one fails with `Reconnected` when the tab has another or none, before a new one opens. That does not end the session, which other tabs can have transactions in. The console names it for every run that it prepared, and for exports. A connection that a dropped question lost answers `Lost` until somebody heard it. MongoDB has no such id.
- The question before a change on production is labelled on the tab's connection, so that it sees the real path, role, settings and temporary objects. It waits for its turn like a run, and the wait counts towards its 10 seconds. Dropping it stops it. In an open transaction it looks names up behind a savepoint, because a lookup that is stopped would fail the transaction. It asks the server nothing when no label depends on it. Two things are left behind in a transaction: its first snapshot, so `set transaction` in the next source comes too late when that one also needs a lookup, and locks on the catalogs that were read.
- Catalog calls, pages and counts read in read-only transactions. Each call has 30 seconds, and a page or a count waits for its turn within them. Each transaction has 64 MiB. A lookup for a label has 10 seconds, on the server too, so one that was dropped does not hold up the next.
- `Session::browse` and `Session::count` are given no gate, and both can run functions that a read-only transaction does not stop, such as `pg_terminate_backend`. So each is labelled in the transaction it runs in, and only a `Read` is sent. Views that call a function which may change data, and tables with a column whose type does, cannot be opened. The error says why, and that a query in a tab still can.
- SQL that we write is built as a tree, turned into text by `pg_query`, and must parse back to the same tree.

### SQL Server

- The driver is `mssql-tds`, Microsoft's own, in Rust. It is asynchronous, reads one row at a time and has every type of the server.
- A session has the same connections as for Postgres: one for each tab that ran something, and five others at most, for the same purposes. Each call has the same limits of time, and each query in it 64 MiB. All definitions that one lookup reads have 64 MiB together, and names beyond that make the label High.
- The server has no read-only transaction, so nothing stands behind the label. A read-only run therefore sends only what is a `Read`, begins a transaction before each statement and rolls it back afterwards. It is refused while the tab has a transaction open, because the rollback would end that one. The option `ApplicationIntent=ReadOnly` is passed on, but only changes something on an availability group.
- T-SQL has no separator between statements, and no parser of the server that we could use. The splitter sends each piece as a batch of its own. It ends a piece at `;`, at a line that says `GO`, and before a keyword that can only start a statement. What shares variables or labels stays together, and so do the body of a procedure and a batch that asks about the statement before, as `scope_identity()` and `@@rowcount` do. The statement under the cursor still runs without the others. Such a batch is `High` when any part of it does more than read. When it returns rows more than once, each result gets a tab of its own. A run stops at the first piece that fails. Inside a piece of several statements the server decides, and goes on after most errors.
- Messages from `print` and `raiserror` arrive when their statement ends, because the driver keeps them until then.
- The labels of a tab are looked up on its own connection, as for Postgres. A lookup never causes an error, because one could roll back the open transaction. One that takes too long ends the connection of that tab only, and the run says that an open transaction is gone. What an unusual setting, such as `set rowcount 1`, does to the answer makes the label High.
- A connection has one database for good. `use` works in a tab until the tab closes.
- A server can send the driver to another address, as Azure SQL does with the connection policy `Redirect`. The driver goes there itself, past a tunnel. **Known limit:** through a tunnel, set the policy to `Proxy`.
- The driver takes no certificate authority. The certificate in the settings of a connection has to be the server's own.
- Edits run in one transaction. An update compares the key and the old values of the changed columns, byte for byte, and a delete those of the whole row. Each must change exactly one row, and the table must be the same after it as before. A table with an `instead of` trigger cannot be edited, because the server counts the rows that the trigger was given and not what it did with them.

### MongoDB

- Each catalog call has 30 seconds, with the time it waits for others, and keeps at most 64 MiB of answers, a page 16 MiB. The server gets the time left as `maxTimeMS`, and stops by itself when a call is dropped. Pages take turns, and so do exact counts, so slow ones cannot use up the driver's connections.
- `Session::browse` and `Session::count` are given no gate, and a filter can hold JavaScript in `$where`, `$function` or `$accumulator`. So each is labelled, and only a `Read` is sent. The pipeline of a view can hold it too, and the server then ignores `maxTimeMS`. So the pipelines behind a view are read first, and a view with JavaScript is not browsed, counted or sampled.
- A page sorted by a field other than `_id` is sorted by a key that the server works out for each document. A filter's `$gt` only finds values of one type, so paging with it would skip every other type. No index has that key, so sorting all documents by it takes about a second per million. Without a filter, and when an index has the order of the field, the server first uses that to narrow the documents down to about a page, in milliseconds for 10 million documents. The order stays the same, because the key still decides it.
  - An index keeps equal values in no order that we can use. So the page is put together from what is left of the last value, all values that fit as a whole, and the start of the next one. The first and the last part are read by `_id`, and the server picks the index for that.
  - `$gt` in `$expr` does compare values of any two types, and starts behind a value. `min` with `hint` would start at it and go through all documents with the same value again.
  - `explain` says whether there is such an index. It takes no more than the right to read the collection. The index may have more fields behind this one. One that is multikey for the field, sparse, hidden, partial or has another collation does not count.
  - The page is sorted in full instead when the server does not have or allow one of these commands, and when documents that it was made of went away meanwhile. Any other failure is shown, because sorting in full could take much longer.
  - A page with a filter is always sorted in full. A filter that few documents match would otherwise make the server go through nearly the whole index, one document at a time.

- The code of a script runs in `datawicket-script`. Its database methods, such as `find`, run in the app, in `datawicket-mongo`. Each method builds the commands it needs: one, or several for a large `insertMany` or a `bulkWrite`. The label, the gate and the server all get those same documents, so there is no second description of the work that could be wrong. What the commands of one method do is one operation, with the highest of their labels.
- Every command of a run carries a comment that is unique to it. When the run ends while the server still works on one of them, however it ends, that work is found by the comment and killed. Cursors that the script left open are closed. If the server does not stop within 5 seconds, or does not let us stop it, the connections are dropped and the run ends as `StopUnconfirmed`. A connection that breaks once a command may have been sent ends the run as `Lost`.
- A preview is a script that we write from the parsed arguments. It runs read-only and through the gate, like any other script.
- Edits use a transaction on a replica set or through `mongos`. A single server has none, so there `PartlySaved` says how many were saved. A delete or a replacement compares the whole document, but not how an equal number is written: a decimal `1.0` that became `1.00`, `0.0` that became `-0.0`, or an integer inside an object that became the same `double`.

## Adding a database type

1. New crate that implements `Engine` and `Session`.
2. Label each operation with a `Risk` and `Trait`s. The access table, approvals, defaults and temporary grants then work with no changes.
3. Add its logo to the icon set and one line to the registry.

That is enough to connect, browse, edit and run. Some of what surrounds the editor is written for Postgres or MongoDB: completion of SQL quotes names as Postgres does, which SQL Server understands too, completion of JavaScript is for `mongosh`, and agents are told about the two by name. [new-database.md](new-database.md) lists those places.

Add a new `AccessRule` only for behaviour that cuts across databases. Never add a setting for one database.

## Threads

| Work | Where |
|---|---|
| UI | Main thread |
| Networking, broker, store calls | One Tokio multi-thread runtime started by the app |
| SQLite | `spawn_blocking`, one connection behind a mutex |
| QuickJS | A new process per script. It waits for each call that it sends to the app |
| Parsing for completion and hints | Background executor. Results for an old text version are dropped |

The UI holds entities that receive runtime events through a channel and a `cx.spawn` loop.

## Storage

`~/Library/Application Support/DataWicket/datawicket.db`, mode 0600, WAL. Debug builds with `DATAWICKET_DEV_SECRETS=1` use `development.db`, because they seal with another key.

| Table | Columns |
|---|---|
| `folders` | id, parent_id, name, position |
| `connections` | id, folder_id, position, name, engine, environment, spec (JSON: target, sign-in, route, TLS), seal |
| `access_levels` | connection_id, read, change, high, seal |
| `agents` | id, name, identity (JSON), signer (the name in the certificate, only shown), created_at, last_used_at, blocked, seal |
| `agent_connections` | agent_id, connection_id |
| `temporary_grants` | agent_id, connection_id, up_to, until, seal |
| `history` | id, connection_id, agent_id (null for you), database (where the run started; null on engines without a choice), source, started_at, took_ms, rows, outcome, may_have_changed |
| `approvals` | id, agent_id, connection_id, source, reason, risk, asked_at, decided_at, decision |
| `saved_queries` | id, connection_id (nullable), database (nullable, only used on that connection), name, source, updated_at |
| `tabs` | id, position, connection_id (nullable), kind, text, state (JSON: the saved query it belongs to, and the database that was picked) |
| `catalogs` | connection_id, objects (JSON, names and types only), fetched_at |
| `settings` | key, value (JSON) |

- `seal` is explained in [Seals](security-design.md#seals). The `agents` seal also covers its rows in `agent_connections`. The `connections` seal leaves out `folder_id` and `position`.
- Times are whole nanoseconds since 1970 in UTC, saved as integers so SQLite can compare and index them.
- `position` is shared by the folders and connections inside the same folder.
- Deleting a connection deletes its levels, grants and catalog, and takes it from every agent. Its tabs and saved queries stay, with no connection.
- `history` and `approvals` keep the ids of deleted connections and agents, so a query an agent ran never looks like one of yours.
- `history` and `approvals` each keep the newest 10,000 entries of every owner, at most 32 MB of source and reason. Both limits count twice: in `history` for runs that may have changed data and for the rest, in `approvals` for answers of the person and for denials and expiries. Of a source that was denied by rule, only the first 4 KiB are saved.
- Changing anything about a connection but its place deletes its temporary grants. Changing its levels does too. Blocking an agent, or taking a connection away from it, deletes those that it had. Pausing all agents deletes all.
- Opening the store deletes all `temporary_grants`, so none survives a crash.
- `approvals` is a record of finished decisions. Pending requests live only in memory, so nothing on disk can approve one.
- A script from the history or a saved one opens on its database, and only a person moves the tab to another one. Going back to the connection's own when the server does not list the database could send a write to a place that the script was not written for.
- Query results are never written to disk.
- Migrations are numbered SQL files applied in order with `PRAGMA user_version`.

## The app bundle

- A single disk image supports Apple Silicon and Intel. Launch at login requires macOS 13 or later.
- `packaging/` has one script for each step, so everything but the notarization can be tried without a certificate. `packaging/app.toml` holds the names and ids, and a test in `crates/mcp-bridge` compares them with those in the code. [packaging/README.md](../packaging/README.md) says how to release.
- The release workflow builds and signs in separate jobs, so that the build scripts of the dependencies never run where the certificate is.
- Homebrew's `datawicket-mcp` is a link into the app. macOS tells the app the real path of a program that was started through a link, so the bridge is recognised. `--install` writes the real path too, because the link belongs to Homebrew and the app does not.
- The Keychain goes by the user and ignores `HOME`. A release build does not start with another `HOME`, or two data folders would share passwords.
- The app asks GitHub for the newest release at most once a day, when its window comes to the front. It sends its name and version, and follows no redirect. The link that it opens is built from the version number, never taken from the answer.
