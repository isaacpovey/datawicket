# DataWicket v1 plan

A macOS database client for Postgres and MongoDB, written in Rust with GPUI. AI agents can use it over MCP, and you approve what they run. Open source, GPL-3.0-or-later.

The name DataWicket appears in crate names, one `APP_NAME` const and `packaging/app.toml`. The name was free on crates.io, Homebrew, npm and GitHub on 2026-12-23. Trademarks and domains are not checked.

## Read first

| File | What it settles |
|---|---|
| [00-product.md](00-product.md) | What v1 does, what it leaves out |
| [01-architecture.md](01-architecture.md) | Crates, core types, threads, storage, how to add a database type |
| [02-security.md](02-security.md) | Agent identity, access levels, approvals, threat model |
| [03-ui.md](03-ui.md) | Screens, tokens, keyboard, states |
| [AGENTS.md](../../AGENTS.md) | Code, security and test rules |
| [05-porting-map.md](05-porting-map.md) | What to take from dbflux, from which file, and what to leave |
| [crates/core](../../crates/core), [crates/access](../../crates/access) | The shared Rust types and access rules |
| [spikes/](spikes/) | Two working proofs: agent identity, app with no windows |
| [mockups/](mockups/) | The 12 screens |
| [icon/](icon/) | App icon and menu bar icon |

## How to run it

Each file in `tasks/` is one unit of work for one agent and one PR. Its status lives in its [GitHub issue](https://github.com/isaacpovey/datawicket/issues), which also shows what blocks it.

1. Pick an open, unassigned issue that nothing blocks, and assign it.
2. Give the agent the task file, `AGENTS.md`, and the sections the task links to.
3. The agent works in its own git worktree, branched from `origin/main`.
4. It is done when every line under "Done when" passes, the `datawicket-review` skill finds nothing to fix, and CI is green.
5. Put `Closes #<issue>` in the PR.

Rules for the agent:

- `crates/core` and `crates/access` are the source of truth for shared types. If a task needs a change there, make it a separate small PR first, because other tasks depend on it.
- Only touch the crates the task names. Two tasks in the same wave never own the same crate.
- If something in the plan is wrong, fix the plan file in the same PR and say so in the description.
- Do not add features, fallbacks or settings the task does not list. Write the idea in the PR description instead.

## Tasks

Issue numbers match task numbers: T05 is #5. T29 was added later and is #41. Everything in a wave can run at the same time once its dependencies are merged.

| Issue | Task | Needs | Size |
|---|---|---|---|
| | **Wave 0: foundation** | | |
| [#1](https://github.com/isaacpovey/datawicket/issues/1) | [T01 Repo, CI and contracts](tasks/T01-repo.md) | | S |
| | **Wave 1: parts that stand alone** | | |
| [#2](https://github.com/isaacpovey/datawicket/issues/2) | [T02 Store and folders](tasks/T02-store.md) | T01 | S |
| [#3](https://github.com/isaacpovey/datawicket/issues/3) | [T03 Secrets and AWS sign-in](tasks/T03-aws.md) | T01 | M |
| [#4](https://github.com/isaacpovey/datawicket/issues/4) | [T04 SSH and SSM tunnels](tasks/T04-tunnels.md) | T01 | M |
| [#5](https://github.com/isaacpovey/datawicket/issues/5) | [T05 Postgres: connect and run](tasks/T05-postgres-run.md) | T01 | L |
| [#6](https://github.com/isaacpovey/datawicket/issues/6) | [T06 MongoDB: connect and values](tasks/T06-mongo-connect.md) | T01 | M |
| [#7](https://github.com/isaacpovey/datawicket/issues/7) | [T07 JavaScript runtime](tasks/T07-js-runtime.md) | T01 | L |
| [#8](https://github.com/isaacpovey/datawicket/issues/8) | [T08 UI kit and app shell](tasks/T08-ui-shell.md) | T01 | L |
| [#9](https://github.com/isaacpovey/datawicket/issues/9) | [T09 Agent identity, socket and bridge](tasks/T09-identity.md) | T01 | L |
| | **Wave 2: engines complete** | | |
| [#10](https://github.com/isaacpovey/datawicket/issues/10) | [T10 Postgres catalog](tasks/T10-postgres-catalog.md) | T05, T11 | M |
| [#11](https://github.com/isaacpovey/datawicket/issues/11) | [T11 Postgres risk, preview and edits](tasks/T11-postgres-risk.md) | T05 | L |
| [#12](https://github.com/isaacpovey/datawicket/issues/12) | [T12 MongoDB catalog and sampling](tasks/T12-mongo-catalog.md) | T06 | M |
| [#13](https://github.com/isaacpovey/datawicket/issues/13) | [T13 MongoDB playground engine](tasks/T13-mongo-scripts.md) | T06, T07 | L |
| [#14](https://github.com/isaacpovey/datawicket/issues/14) | [T14 Connection manager](tasks/T14-connection-manager.md) | T02 to T06 | M |
| | **Wave 3: the client** | | |
| [#15](https://github.com/isaacpovey/datawicket/issues/15) | [T15 Sidebar, folders and connection form](tasks/T15-connections-ui.md) | T08, T14 | L |
| [#16](https://github.com/isaacpovey/datawicket/issues/16) | [T16 SQL console and result grid](tasks/T16-sql-console.md) | T08, T11, T14 | L |
| [#17](https://github.com/isaacpovey/datawicket/issues/17) | [T17 SQL completion](tasks/T17-sql-completion.md) | T10, T16 | M |
| [#18](https://github.com/isaacpovey/datawicket/issues/18) | [T18 MongoDB playground UI](tasks/T18-mongo-ui.md) | T13, T16 | M |
| [#19](https://github.com/isaacpovey/datawicket/issues/19) | [T19 MongoDB completion](tasks/T19-mongo-completion.md) | T12, T18 | M |
| [#20](https://github.com/isaacpovey/datawicket/issues/20) | [T20 Table and collection data](tasks/T20-data-view.md) | T10 to T13, T16 | L |
| [#21](https://github.com/isaacpovey/datawicket/issues/21) | [T21 Structure and schema views](tasks/T21-structure.md) | T10, T12, T16 | M |
| [#22](https://github.com/isaacpovey/datawicket/issues/22) | [T22 Palette, history and saved queries](tasks/T22-palette.md) | T16 | M |
| [#41](https://github.com/isaacpovey/datawicket/issues/41) | [T29 Script process](tasks/T29-script-process.md) | T07 | M |
| | **Wave 4: agents** | | |
| [#23](https://github.com/isaacpovey/datawicket/issues/23) | [T23 Broker and approvals](tasks/T23-broker.md) | T09, T11, T13, T14, T29 | L |
| [#24](https://github.com/isaacpovey/datawicket/issues/24) | [T24 MCP tools](tasks/T24-mcp.md) | T23 | M |
| [#25](https://github.com/isaacpovey/datawicket/issues/25) | [T25 Agents page and connect sheet](tasks/T25-agents-ui.md) | T15, T23 | M |
| [#26](https://github.com/isaacpovey/datawicket/issues/26) | [T26 Approvals and background use](tasks/T26-approvals-ui.md) | T16, T23 | M |
| | **Wave 5: release** | | |
| [#27](https://github.com/isaacpovey/datawicket/issues/27) | [T27 Packaging and signing](tasks/T27-packaging.md) | T24, T26 | M |
| [#28](https://github.com/isaacpovey/datawicket/issues/28) | [T28 Real AWS and release checks](tasks/T28-release.md) | all | M |

The longest chain is T01, T05, T14, T16, T20. Start T05 and T08 first if agents are limited.

First usable build: after wave 3 it replaces dbflux for daily use, without agents.

## Checked before writing this plan

- All main dependencies compile together at the versions in `01-architecture.md` (`cargo check`, 75 s, macOS 27).
- A GPUI app keeps running with no windows, shows a menu bar item, and opens and closes a window when a socket message arrives. Idle: 0% CPU, 89 MB in a debug build.
- The app can read who is on the other end of its Unix socket, walk up to the agent, and confirm it is Claude Code signed by Anthropic. 9 to 31 ms.
- `crates/core` and `crates/access` pass clippy with the plan's lint rules, and their five tests.

## Not checked

- That a notification banner appears once a person has pressed Allow. Everything up to that prompt works, see "Notifications" in `02-security.md`.
- The PostgreSQL trademark policy allows the name freely but asks for permission for most uses of the elephant logo. A person must ask before the first release.
- A real RDS or Atlas sign-in from this code. T28 does it.
- Whether the name is free as a trademark.

## Needed from a person

- The first signed trial, and its checks: see `packaging/README.md`. The certificate and the notary key are there.
- A read-only RDS user and Atlas user reachable with AWS IAM, before T28.
- `session-manager-plugin` installed on any machine that tests SSM.
