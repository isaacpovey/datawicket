# T06 MongoDB: connect and values

**Needs:** T01. **Owns:** `crates/mongo` (T12 and T13 add their own files later).

## Goal

Connect to MongoDB, and turn BSON into `Value` and back with nothing lost.

## Build

**Connect**
- `parse_url` for `mongodb://` and `mongodb+srv://`. Other options are kept in `Target::options` and passed to the driver. Options the driver does not know are refused.
- `validate`:
  - `AwsIam`: Direct only, verified TLS, no user, password or `authMechanismProperties`.
  - `Ssh`: exactly one host, no TLS, and `directConnection=true` is added. The driver cannot check a certificate for a name it did not dial.
  - `AwsSsm`: not supported.
- For `AwsIam`: set mechanism `MONGODB-AWS` and source `$external` before SRV lookup. Give the driver a credential provider that calls `credentials.aws_keys()` for each sign-in.
- A URL has no place for an AWS profile, so `MONGODB-AWS` in one gives the profile `default`. That mechanism with any other sign-in is refused, because the driver would use whatever AWS keys it finds on the machine.
- One client per connection, pool of 6, `appName` set. These beat the options, and so does `retryWrites=false`: a write is approved once, so the driver must not send it twice.
- Verified TLS trusts the driver's built-in Mozilla roots or the given CA file, not the macOS Keychain.
- `server()` from `buildInfo` and `connectionStatus`.

**Values**
- `Value` ⇄ `Bson` for every BSON type. Types without their own variant use `Tagged`: `regex`, `timestamp`, `code`, `symbol`, `minKey`, `maxKey`, `dbPointer`, and binary with a subtype. Also `codeWithScope`, `undefined`, `date` for years that `time` cannot hold, and `decimal128` for bytes that its text would not give back.
- `Tagged` values that came from BSON convert back exactly.
- Read from raw BSON, because `Document` drops repeated field names and follows any depth of nesting. Repeated names are shown but not written back. More than 200 levels is an error.
- `Decimal128` is text both ways. `int` and `long` stay different.
- `to_shell_text(&Value)` prints mongosh syntax: `ObjectId("…")`, `ISODate("…")`, `NumberLong("…")`. mongosh has no `undefined` or `DBPointer`, so those come out as the old shell wrote them. A date past JavaScript's range (8.64e15 ms from 1970) is an error. So is a document whose fields a JavaScript object would reorder, because their names are whole numbers.

## Done when

- [ ] Every BSON type goes to `Value` and back unchanged, tested with generated documents (`proptest`).
- [ ] Field order is kept.
- [ ] The cases in dbflux's `aws_iam/tests.rs` pass against our `validate`.
- [ ] Integration test connects to MongoDB 6 and 8, with and without a password, and through an SSH container.
