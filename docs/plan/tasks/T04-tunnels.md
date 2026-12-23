# T04 SSH and SSM tunnels

**Needs:** T01. Uses `find_tool` from T03; if it is not merged, take the tool's path as an argument. **Owns:** `crates/tunnel`.

## Goal

`Tunnel::open(OpenTunnel { route, target }) -> Tunnel` with `local_address()`. Dropping it closes everything.

## Build

**SSH** with `russh`
- Reads `~/.ssh/config` for host aliases, user, port, key and `ProxyJump`.
- Signs in with the SSH agent, then the key file. A key with a passphrase asks for it once per app run.
- Checks `known_hosts`. An unknown host returns `TunnelError::UnknownHost { fingerprint }` so the form can ask. A changed key is refused with no way to skip it.
- Listens on `127.0.0.1:0` and forwards each connection.
- Keepalive every 15 s. When the link drops, `Tunnel::closed()` resolves.

**SSM** by running `aws ssm start-session`
- Port `dbflux_ssm/src/process.rs` to `tokio::process`, with `kill_on_drop`.
- Build the parameters with `serde_json`, not `format!`.
- Check for `session-manager-plugin` before starting. Missing is `MissingTool("session-manager-plugin")`.
- Ready when the local port accepts a connection, checked every 200 ms for up to 30 s. If the process exits first, fail at once.
- Expired session in the output becomes `AwsSessionExpired`.
- Start it in its own process group and stop the group. `aws` starts the plugin as a child, which otherwise stays running.

## Done when

- [ ] SSH test against an OpenSSH container: agent key, file key, unknown host, changed host key.
- [ ] SSM test with a fake `aws` script: ready, slow, exits early, expired session, missing plugin.
- [ ] After dropping an SSM tunnel, no `session-manager-plugin` process is left. The fake script starts a child to prove it.
