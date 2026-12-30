<img src="packaging/icon/icon.svg" width="96" alt="">

# DataWicket

A macOS client for Postgres, SQL Server and MongoDB. AI agents such as Claude Code, Codex and Cursor can use your databases through it, and you decide what they may run. Written in Rust with [GPUI](https://www.gpui.rs).

[Download for macOS](https://github.com/isaacpovey/datawicket/releases/latest) · [Build from source](#build-it)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/sql-console-dark.png">
  <img src="docs/images/sql-console-light.png" alt="A SQL query on a production connection that is read only, with its ten result rows in a table below">
</picture>

The MongoDB playground runs JavaScript and lists every operation that reached the server:

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/playground-dark.png">
  <img src="docs/images/playground-light.png" alt="A script that finds open carts and loops over them, the documents as a tree, and a list of 51 reads">
</picture>

An agent asks to change data, and you see the statement, the number of rows and the values before and after:

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/approval-dark.png">
  <img src="docs/images/approval-light.png" alt="Claude Code wants to update 1,284 rows in orders. Buttons to reject it, to allow reads and changes for one hour, and to run it once on production">
</picture>

## Install

Needs macOS 13 or later, on Apple Silicon or Intel.

Download the `.dmg` from the [latest release](https://github.com/isaacpovey/datawicket/releases/latest). Open it and drag DataWicket to Applications.

DataWicket does not update itself. It asks GitHub at most once a day whether there is a newer version, and shows a line in the sidebar if there is. GitHub sees your IP address, the name DataWicket and its version, and nothing else is sent.

## Start

1. Press Command-N and paste a Postgres, SQL Server or MongoDB URL, or fill in the fields. Give the connection a name.
2. Choose Development, Staging or Production. Production starts table views read only and gives agents fewer rights. Choose **Read only** on the connection to block writes in every tab and for agents.
3. Press **Test**, then **Save and open**. If the test fails, it names the step that did.
4. Click a table in the sidebar to browse it, or press Command-T for a query. Command-Return runs the statement under the cursor, or the whole script in MongoDB.
5. Command-K finds tables, connections, saved queries and commands.

SQL and JavaScript consoles always open read only. On a **Read and write** connection, click **Read only** in the console to enable writes for that tab.

To let an agent in, see [Connecting agents](docs/connecting-agents.md).

### Read replicas

For Postgres, enter the writer as the main host. Under **Reader**, choose **Separate address** to reuse the writer's credentials or select a saved connection for the same database and environment. The pair shares one sidebar entry. Use **Edit reader** to change the reader's own settings.

Choose **Fail read** to require a reader or **Use writer** to allow fallback when connecting. Transactions, mixed batches and edits stay on the writer. DataWicket never retries a failed statement on a different server.

For MongoDB, set **Read preference** to `secondary` to require a secondary or `secondaryPreferred` to allow the primary when no secondary is available. Writes go to the primary.

Replicas can lag. After a grid edit, DataWicket checks conflicts and reloads saved values on the writer or primary. Click **Auto reads** in a tab to get fresh results from the writer or primary. Click again to return to automatic routing. Other tabs and agents keep their own routes.

## What it does

**Connect**
- Postgres, SQL Server and MongoDB, sorted into folders.
- Sign in with a password, kept in the Keychain, or with AWS IAM: RDS and Aurora for Postgres, `MONGODB-AWS` for Atlas. It uses the profiles in `~/.aws` and can start `aws sso login` for you.
- An RDS Proxy works, with two limits of its own: a query cannot be cancelled, and a connection with a `search_path` is refused.
- SQL Server 2017 and later, and Azure SQL, with a SQL Server login and its password. Windows and Microsoft Entra sign-in do not work yet.
- Reach Postgres and SQL Server directly, over SSH or through AWS SSM. Reach MongoDB directly, or over SSH when it is a single host without TLS.
- AWS IAM needs TLS with a checked certificate, and does not work over SSH.

**Query**
- A SQL console with completion from your schema. Rows appear as they arrive, and a query can be cancelled.
- A MongoDB playground that runs JavaScript as in `mongosh`, with variables, loops and cursors. Fields for completion come from a sample of your documents.
- History and saved queries.

**Browse and edit**
- Tables and collections with filters, sorting and links along foreign keys.
- Edits collect in a bar that shows the exact statements before you save. A save fails if someone else changed the row in the meantime.
- The structure of a table, a diagram of its relations, and a schema for a collection worked out from a sample.

**Agents**
- Any agent that can start an MCP server as a command. Each one sees only the connections you tick.
- For each connection you set reading, changing data and high risk changes to allow, ask or deny. [How that works](docs/connecting-agents.md), and [what it does not protect you from](docs/security.md).

**Outside the current scope**
- Windows, Linux and other databases.
- Password managers, sync between computers, teams and plugins.
- Charts, dashboards, schema migrations and import.
- A chat inside the app, and agents on another computer.

## Build it

You need:

- [rustup](https://rustup.rs). It reads the Rust version from `rust-toolchain.toml`. The `cargo` from Homebrew does not.
- Xcode, not only its command line tools, because the build compiles Metal shaders.

```sh
git clone https://github.com/isaacpovey/datawicket.git
cd datawicket
cargo build -p datawicket -p datawicket-mcp -p datawicket-js
DATAWICKET_DEV_SECRETS=1 cargo run -p datawicket
```

The first build takes several minutes. The first command builds three programs: the app, the one that agents start, and the one that runs MongoDB scripts. `cargo run` alone builds only the app.

`DATAWICKET_DEV_SECRETS=1` keeps passwords in memory instead of in your Keychain, and uses a data file of its own. You type the passwords again after each start. This is a build for development. It lacks some of the protection of a signed release, see [Security](docs/security.md#builds-from-source).

Sample databases to try it with, if you have Docker:

```sh
docker compose -f docker/compose.yaml up --wait postgres-18 mongo-8
```

| | URL |
|---|---|
| Postgres 18 | `postgres://shop:shop@localhost:54318/shop` |
| MongoDB 8 | `mongodb://localhost:27608/activity?directConnection=true` |
| SQL Server 2025, which only starts when you name `sqlserver-2025` | `sqlserver://shop:shop@localhost:14325/shop` |

`docker compose -f docker/compose.yaml --profile sqlserver down --volumes` removes them.

## More

- [Connecting agents](docs/connecting-agents.md)
- [Security](docs/security.md), and [how to report a hole](SECURITY.md)
- [Contributing](CONTRIBUTING.md), and [how to add a database type](docs/new-database.md)
- [Contributors](CONTRIBUTORS.md) · [GitHub Issues](https://github.com/isaacpovey/datawicket/issues)

## Licence

[GPL-3.0-or-later](LICENSE). You may use DataWicket for anything, including commercial work. If you pass it on, changed or not, you must offer the source under the same licence. [NOTICE](NOTICE) lists the code that came from other projects.
