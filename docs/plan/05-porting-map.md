# What to take from dbflux

Source: `https://github.com/0xErwin1/dbflux`, commit `9494af22a552e5fe50c557373bb8c3f9d223b652`. MIT OR Apache-2.0, copyright 2025 Ignacio Perez. We use it under MIT, which GPL v3 allows. Paths below are under `crates/`.

"Port" means take the logic and its tests, then rewrite to our types and to async. dbflux uses blocking drivers; we do not.

## Take

| From | Lines | What | Task |
|---|---|---|---|
| `dbflux_aws/src/rds_iam.rs` | 136 | RDS token signing. Drop the thread and runtime wrapper; we are async already | T03 |
| `dbflux_aws/src/auth.rs` from 1065, `named_profile_credentials` | 50 | Read the profile again at each sign-in, not shadowed by exported keys. Drop the `egress` parts | T03 |
| `dbflux_aws/src/config.rs` from 90 | | List profiles, refresh when the file changes | T03 |
| `dbflux_ssm/src/process.rs` | 408 | Start the SSM port forward, wait until it is ready, stop it on drop | T04 |
| `dbflux_ssh/src/{host_key,dial,ssh_config.rs}` | | Known hosts, ssh config, dialling | T04 |
| `dbflux_driver_postgres/src/driver/rds_iam_profile.rs` | 472 | Endpoint checks, region from host name | T03, T05 |
| `dbflux_driver_postgres/src/driver/rds_iam.rs` | 103 | Dial the tunnel while checking the real host's certificate | T05 |
| `dbflux_driver_postgres/src/tls/` | 612 | Certificate handling cases and tests. We use rustls, not native-tls | T05 |
| `dbflux_driver_postgres/src/driver/mod.rs` 4233 to 5706 | | Decoding each Postgres type | T05 |
| same file, 1914 to 1962 and 2114 | | Cancelling | T05 |
| same file, 2301 to 2328 and 3643 to 4104 | | Catalog SQL | T10 |
| `dbflux_driver_mongodb/src/aws_iam/` | 339 | Atlas IAM checks and tests | T06 |
| `dbflux_driver_mongodb/src/document_codec.rs` | 1792 | BSON cases and tests worth covering | T06 |
| `dbflux_driver_mongodb/src/driver.rs` 4440 to 4620 | | Sampling with `$sample`, falling back to `find().limit()` | T12 |
| `dbflux_js/src/limits.rs`, `scan.rs` | 370 | Limits and the static scan, with tests | T07, T13 |
| `dbflux_js/src/engine.rs` tests | | The list of behaviours to keep | T07, T13 |
| `dbflux_core/src/query/relaxed_json.rs` | 134 | Lenient JSON in filter boxes | T12 |

## AWS IAM details that are easy to get wrong

- Sign the **real** RDS host and port, even when the socket goes to a tunnel on 127.0.0.1.
- For Postgres through a tunnel, keep `host` as the RDS name and set `hostaddr` to 127.0.0.1. TLS then checks the right name.
- Pass the database user to the SDK as is. `aws-sdk-rds` 1.171.0 URL-encodes it, so encoding it first signs the wrong name.
- A named profile must beat `AWS_ACCESS_KEY_ID` in the environment. Otherwise you sign in to the wrong account.
- RDS tokens last 15 minutes and are only checked at sign-in. Make one per connection; never cache.
- IAM always needs verified TLS. Refuse to save anything else.
- RDS Proxy refuses a connection that sends the start-up parameter `options`, even empty, so a `search_path` cannot be set through one. It also ignores cancel requests, so a run that is cancelled or reaches its time limit there gives up its connection after 15 seconds. The error then names which of the two it was, and says that the database may have finished.
- RDS certificates chain to Amazon's RDS roots, which macOS does not trust. Bundle the public RDS bundle and let the user override it.
- Atlas: set the auth source to `$external` **before** resolving SRV, or a DNS record can change it.
- Atlas: refuse a user name, password or `authMechanismProperties` in the URL.
- The AWS region comes from the RDS host name (`name.id.<region>.rds.amazonaws.com`), then the profile. A custom DNS name needs it typed in.

## Leave behind

| What | Why |
|---|---|
| `dbflux_js/src/binding.rs` | Passes values through `JSON.stringify`, which drops `undefined`. A filter of `{ _id: undefined }` becomes `{}` and matches everything |
| `dbflux_core/src/query/language_service.rs` classifier | Matches text, so data changes inside a `with` can be missed |
| `dbflux_driver_mongodb/src/query_parser.rs` | Replaced by real JavaScript |
| `Connection` (104 methods) and `DbDriver` (37) traits | Replaced by `Session` and `Engine` |
| `dbflux_policy`, `dbflux_approval`, `dbflux_mcp*` | Agents name themselves, and approval trusts a status column in SQLite |
| The SSO wizard and AWS profile editor, about 5,000 lines | `aws sso login` does it, and SSM already needs the `aws` command |
| `dbflux_storage`, `dbflux_ui*` | Different design |
| All other drivers | Out of scope |
