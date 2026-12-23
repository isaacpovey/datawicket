<img src="docs/plan/icon/icon.svg" width="96" alt="">

# DataWicket

A fast macOS database client for Postgres and MongoDB, with safe access for AI agents. Written in Rust with [GPUI](https://www.gpui.rs).

> **Status: not usable yet.** The design is done and building is about to start. Follow along in the [issues](https://github.com/isaacpovey/datawicket/issues).

![SQL console design](docs/plan/mockups/01-sql-console.webp)

## What it will do

- SQL console for Postgres, and a real JavaScript playground for MongoDB, both with completion from your own schema
- Table, collection and schema views, with edits you review before saving
- Password or AWS IAM sign-in, directly or through SSH and AWS SSM
- Let agents such as Claude Code and Codex query your databases over MCP. You choose which connections each agent can see, and whether reads, changes and high-risk operations are allowed, need approval or are denied

![Approval design](docs/plan/mockups/06-approvals.webp)

## Contributing

- [Plan](docs/plan/README.md): product, architecture, security and tasks
- [AGENTS.md](AGENTS.md): the rules for all code here, whoever or whatever writes it

## Licence

[GPL-3.0-or-later](LICENSE). You can use DataWicket for anything, including commercial work. If you distribute it or a modified version, you must make the source available under the same licence. Parts will be adapted from other projects; see [NOTICE](NOTICE).
