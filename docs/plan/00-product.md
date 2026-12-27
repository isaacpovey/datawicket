# Product

For developers who use Postgres and MongoDB every day and let AI agents query them. It should feel like Linear or T3 Code: quiet, fast, keyboard first.

## In v1

**Connections**
- Postgres and MongoDB, each shown with its logo.
- Folders, nested as deep as you like. Drag to move and order.
- Paste a URL or fill in fields. Environment is Development, Staging or Production.
- Password sign-in (kept in the Keychain) and AWS IAM sign-in.
- Postgres reached directly, through SSH, or through AWS SSM. MongoDB reached directly, or through SSH for a single host without TLS.
- A test that says which step failed and offers the fix.

**AWS IAM**
- RDS and Aurora Postgres with IAM tokens, a new token for each connection.
- Atlas with `MONGODB-AWS`.
- Uses the AWS profiles already in `~/.aws`, both SSO and shared credentials.
- When a session has expired, a "Sign in to AWS" button runs `aws sso login`.

**SQL console**
- Run all, or the statement under the cursor. Cancel. Results stream in.
- Completion from the real schema: tables, columns, joins from foreign keys, enum values, functions.
- Errors underlined at the position Postgres reports.

**MongoDB playground**
- Real JavaScript with `db`, cursors, `ObjectId`, `ISODate`, loops and functions.
- Completion for collections, methods, operators and field names sampled from your documents.
- A tree of results, printed output, and a list of every operation the script ran.

**Tables and collections**
- Browse, filter, sort, page. Follow foreign keys.
- Edit cells and documents. Changes wait in a save bar that shows the exact statements.
- A save fails if someone else changed the row in the meantime.

**Schema**
- Postgres: columns, indexes, constraints, and a diagram of linked tables.
- MongoDB: fields inferred from a sample, with types, how often each appears, and warnings for mixed types.

**Finding things**
- One palette for tables, columns, saved queries, history and commands.
- Searchable history. Saved queries.

**Agents**
- Works with any MCP client that can start a command. Works when the app's windows are closed.
- You approve an agent once. It stays connected until removed, or after 90 days unused.
- Per connection: Read, Change data and High risk are each set to Allow, Ask or Deny.
- Approve or reject a query with a preview of what it will change.

**Production safety, for people too**
- All consoles and production table views open read-only. Turning on writes lasts for that tab only.
- The run button says "Run on production".

## Not in v1

- Windows and Linux. No choice made here blocks them, except agent identity, which needs an equivalent per platform.
- Other databases. The engine trait allows them.
- Password managers, charts, dashboards, schema migrations, import wizards, sync, teams, plugins.
- An AI chat inside the app.
- Editing AWS profiles. Use the `aws` command.
- Remote or shared MCP access.

## Good means

| | Target |
|---|---|
| Cold start to a usable window | under 1 s |
| Typing in a 5,000-line file | no dropped frames at 120 Hz |
| Completion popup | under 50 ms after a keystroke |
| Scrolling 100,000 rows | no dropped frames |
| Background app, no windows | under 150 MB, 0% CPU when idle |
| Agent read on an Allow connection | under 100 ms on top of the query |
