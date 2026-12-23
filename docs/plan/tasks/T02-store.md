# T02 Store and folders

**Needs:** T01. **Owns:** `crates/store`.

## Goal

Save and load everything that outlives a run. See "Storage" in `01-architecture.md`.

## Build

- `Store::open(OpenStore { path, sealer })`: file mode 0600, WAL, foreign keys on, numbered migrations.
- Repositories, one per area: `Connections` (with folders), `Agents`, `History`, `SavedQueries`, `Tabs`, `Catalogs`, `Settings`. Each takes the `Store` and offers async methods.
- Folders nest. `move_to(MoveItem { item, folder, position })` handles folders and connections. Moving a folder into itself or its own child returns `StoreError::FolderLoop`.
- Deleting a folder moves its contents to its parent, in one transaction.
- Creating a connection writes its `access_levels` row from `Levels::for_environment`. Changing the environment later leaves the levels alone.
- Take core's `Sealer`. Rows listed with `seal` in the storage table use it. `load_agents` returns `Trusted(agent)` or `Tampered(id)`; same for levels, temporary grants and the connections in `load_tree`. `Connections::load` refuses a tampered one. T03 supplies the real key; tests use a fixed one.
- History keeps the last 10,000 entries, trimmed on insert. `History` also records and loads `approvals`.
- `Store::changes()` is a broadcast channel that says which area changed, so views can refresh.

## Done when

- [ ] Tests cover nesting, reordering, the loop error, and folder deletion.
- [ ] A row edited with plain SQL loads as `Tampered`. So does an extra row added to `agent_connections`.
- [ ] A file made by migration 1 opens after migration 2 is added (keep a fixture).
