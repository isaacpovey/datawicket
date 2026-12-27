# T14 Connection manager

**Needs:** T02, T03, T04, T05, T06. **Owns:** `crates/runtime/src/connections/`.

## Goal

One place that turns a saved connection into a working session, for the UI and for agents.

## Build

- `EngineRegistry`: engines by id. `Connections::open(key) -> Arc<dyn Session>`, where the key is the connection and who asks: load, get credentials, open the tunnel, connect. Two callers at once share one attempt.
- Resolve the writer and any separately saved reader from the same verified store snapshot on each open, including session reuse. Changing connection access closes the old session.
- People and agents never share a database session, so an agent cannot see your temp tables or block your tab. They do share the tunnel.
- State per connection and owner on a watch channel: `Closed`, `Opening(step)`, `Open`, `NeedsAwsSignIn(profile)`, `Failed(error)`.
- `test(connection, password)` for the form, reporting each step as it finishes: AWS session, tunnel, certificate, sign-in. It uses unsaved values and leaves nothing open.
- A lost tunnel or server closes the session and says `Lost`. The next use reconnects once. Never repeat a statement on its own: it may already have run.
- Close a session 15 minutes after last use. The timer pauses while a transaction or edit is open.
- After the Mac wakes, check open sessions before using them.
- `ConsoleGate` from `01-architecture.md`.
- History: one entry per run, with the outcome.

## Done when

- [ ] Tests with a fake engine: shared attempt, reconnect after loss, no repeated statement, separate sessions for people and agents.
- [ ] Integration test: Postgres through an SSH container. Kill SSH, and the next query works.
- [ ] `test` with a wrong password reports the tunnel as fine and the sign-in as failed.
