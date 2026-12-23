# T03 Secrets and AWS sign-in

**Needs:** T01. **Owns:** `crates/secrets`, `crates/aws`.

## Goal

Passwords in the Keychain, and everything AWS IAM needs. Read "AWS IAM details" in `05-porting-map.md` first.

## Build

`datawicket-secrets`
- `Secrets` trait: `get`, `set`, `delete` by connection id, plus `seal_key()` which makes a random 32-byte key on first use.
- Keychain implementation. In-memory implementation for tests and for debug builds started with `DATAWICKET_DEV_SECRETS=1`, because unsigned builds get a Keychain prompt after every rebuild. Its seal key is fixed, so saved rows survive a restart, and it does not exist in release builds.
- `KeychainSealer`: core's `Sealer` using HMAC-SHA256 and the seal key.

`datawicket-aws`
- `AwsProfiles::list()`: names, kind (SSO, keys, role, process) and region, from `~/.aws/config` and `~/.aws/credentials`. Respect `AWS_CONFIG_FILE` and `AWS_SHARED_CREDENTIALS_FILE`.
- `AwsSession::check(profile)`: `Valid { expires_at }`, `Expired` or `Broken(kind)`.
- `AwsSession::sign_in(profile)`: runs `aws sso login --profile X`, stops when the caller cancels, 5 minute limit.
- `find_tool("aws")`: apps opened from Finder do not get the shell's `PATH`. Look in `PATH`, then `/opt/homebrew/bin`, `/usr/local/bin`, `~/.local/bin`. Not found is `EngineError::MissingTool`.
- `RdsTokens::sign(TokenRequest)`: ported.
- `profile_keys(profile)`: resolves keys fresh on every call.
- `region_of(host)`: ported.
- `AwsCredentials`, which implements core's `Credentials`: `password()` signs an RDS token and `aws_keys()` resolves keys. Saved and typed passwords go through `runtime`, which keeps the reason when one is missing.

## Watch out

- An expired SSO session must become `AwsSessionExpired { profile }`, not a general error. The form and the agents both rely on it.
- Never put `credential_process` output in an error.

## Done when

- [ ] The ported signing test passes: remote port signed, `reader+one & two` encoded, 900 second expiry, session token present.
- [ ] A named profile wins when `AWS_ACCESS_KEY_ID` is set to something else.
- [ ] Profile parsing covers `sso_session` blocks, `source_profile` and a file with an error in it.
- [ ] `examples/token.rs` prints the session state and a token length for a real profile. Run it by hand, and say so in the PR.
