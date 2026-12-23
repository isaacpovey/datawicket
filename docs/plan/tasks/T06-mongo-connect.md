# T06 MongoDB: connect and values

**Needs:** T01. **Owns:** `crates/mongo` (T12 and T13 add their own files later).

## Goal

Connect to MongoDB, and turn BSON into `Value` and back with nothing lost.

## Build

**Connect**
- `parse_url` for `mongodb://` and `mongodb+srv://`. Unknown options are kept in `Target::options` and passed to the driver.
- `validate`:
  - `AwsIam`: Direct only, verified TLS, no user, password or `authMechanismProperties`.
  - `Ssh`: exactly one host, no TLS, and `directConnection=true` is added. The driver cannot check a certificate for a name it did not dial.
  - `AwsSsm`: not supported.
- For `AwsIam`: set mechanism `MONGODB-AWS` and source `$external` before SRV lookup. Give the driver a credential provider that calls `credentials.aws_keys()` for each sign-in.
- One client per connection, pool of 5, `appName` set.
- `server()` from `buildInfo` and `connectionStatus`.

**Values**
- `Value` ⇄ `Bson` for every BSON type. Types without their own variant use `Tagged`: `regex`, `timestamp`, `code`, `symbol`, `minKey`, `maxKey`, `dbPointer`, and binary with a subtype.
- `Tagged` values that came from BSON convert back exactly.
- `Decimal128` is text both ways. `int` and `long` stay different.
- `to_shell_text(&Value)` prints mongosh syntax: `ObjectId("…")`, `ISODate("…")`, `NumberLong("…")`.

## Done when

- [ ] Every BSON type goes to `Value` and back unchanged, tested with generated documents (`proptest`).
- [ ] Field order is kept.
- [ ] The cases in dbflux's `aws_iam/tests.rs` pass against our `validate`.
- [ ] Integration test connects to MongoDB 6 and 8, with and without a password, and through an SSH container.
