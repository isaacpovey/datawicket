# T01 Repo, CI and contracts

**Needs:** nothing. **Owns:** repo root, `crates/core`, `crates/access`.

## Goal

An empty app that builds, with the shared types in place, so nine tasks can start at once.

## Build

- Cargo workspace with every crate from the table in `01-architecture.md`. Unwritten crates get an empty `lib.rs`.
- Move `contracts/core` and `contracts/access` to `crates/`, and the lint table from `contracts/Cargo.toml` to the root `Cargo.toml`. Delete `docs/plan/contracts`, and point the links in the plan and the review skill at the new place.
- Every crate has `[lints] workspace = true`. The limits are in the root `clippy.toml`. Set `exclude = ["docs"]` on the workspace so the spikes still build alone.
- Put every version from `01-architecture.md` in `[workspace.dependencies]`. Commit `Cargo.lock`.
- `datawicket` opens an empty GPUI window titled `APP_NAME`. `datawicket-mcp` prints its version.
- `rust-toolchain.toml`. The licences, `NOTICE`, `README.md`, `AGENTS.md` and review skill are already in the repo.
- CI on macOS: format, clippy, test. A Linux job runs `cargo deny` (licences and advisories) for the macOS targets, because its action needs Docker. Another Linux job runs the `integration` tests for `postgres`, `mongo` and `tunnel`. T04, T05 and T06 add the first ones.
- Cache Cargo in CI.
- `docker/` with compose files for Postgres 14 and 18 and MongoDB 6 and 8 (replica set, so transactions work), plus one seed data set: `shop` for Postgres and `activity` for MongoDB, matching the mock-ups.

## Done when

- [ ] `cargo run -p datawicket` shows a window.
- [ ] CI is green, and turns red when an `as` cast, an `unwrap` or a four-level nested `if` is added.
- [ ] `main` requires a PR and green CI.
- [ ] The five `datawicket-access` tests pass.
- [ ] `docker compose -f docker/compose.yaml up --wait` gives four seeded servers.
