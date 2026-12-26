# T05 Postgres: connect and run

**Needs:** T01. **Owns:** `crates/postgres` (T10 and T11 add their own files later).

## Goal

Implement `Engine` and the connecting and running half of `Session`.

## Build

**Connect**
- `parse_url` for `postgres://` and `postgresql://`, including `sslmode`, `sslrootcert` and percent-encoding. A password in the URL is returned separately and never stored in `Target`.
- `validate`: routes Direct, Ssh, AwsSsm. `AwsIam` needs verified TLS and cannot use Ssh. SSM needs a host and port.
- `tokio-postgres` with `rustls`. Verified mode uses the macOS trust store, the bundled RDS certificates, and the user's own file if set.
- When `dial` is set: `host` stays the real name and `hostaddr` is the tunnel.
- Call `credentials.password()` for every new server connection.

**Sessions**
- One server connection per `TabId`, made on first use. The others are listed in [01-architecture.md](../01-architecture.md#postgres).
- One time limit per statement from `Limits::time`, counting only the time spent waiting for the server. It is kept on our side and ends in a cancel request, because `statement_timeout` runs on while a slow reader blocks the server.

**Run**
- Split and label each statement right before it runs. See T11.
- `gate.admit`, then run statements one at a time through the extended protocol.
- `read_only` runs each statement inside its own `begin read only` and always rolls back. In a shared transaction, `commit; delete …` would write.
- Read rows as text through a portal, with SQL `fetch` in batches of 500, up to the row or byte limit. The driver only reads portals in binary, which some types do not have. Set `truncated` when there was more.
- Decode every type in the dbflux list to `Value`. Unknown types keep the server's text and become `Tagged`.
- `numeric` stays text. `infinity` dates and years past 9999 become `Tagged`, not an error.
- Cancel sends a real cancel request over the same TLS and tunnel settings. The tab's connection works afterwards. A statement that was cut off is reported as `OperationUndone`, except inside a transaction that the user opened, where the rows may have been cut off after the change was made, except for a `do` or `call`, which can commit on its own, and except when it calls a function that may do anything, such as writing through `dblink`.
- Server errors keep the message, SQLSTATE and position. Turn Postgres's character position into a byte offset.
- `raise notice` becomes `RunEvent::Notice`.
- Known limit: a query with no columns, such as `select from t`, reports an affected count instead of empty rows.
- Known limit: Postgres stores a batch before sending it, and sends all of it even after a cancel. If the rest takes over 15 s to arrive, as wide rows may on a slow link, the run ends as `StopUnconfirmed` and the tab gets a new connection. A transaction that the user opened is lost with the old one.

## Done when

- [ ] Integration tests on Postgres 14 and 18: every type in a fixture table, limits, cancel within 1 s of `pg_sleep(60)`, notices, error position with a multi-byte character before it.
- [ ] A write in a read-only run fails on the server even with a gate that allows everything.
- [ ] TLS tests: right name, wrong name, unknown authority. Same three with `dial` set.
- [ ] One million rows streamed with a slow reader stays under 100 MB.
