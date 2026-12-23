# T04 SSH and SSM tunnels

**Needs:** T01. Uses `find_tool` from T03; if it is not merged, take the tool's path as an argument. **Owns:** `crates/tunnel`.

## Goal

`Tunnels::open(OpenTunnel { route, target }) -> Option<Tunnel>` with `local_address()`. `None` means the route is direct. Dropping a tunnel closes everything.

`Tunnels` is made once per app run. It holds the passphrases and the paths of the home folder, SSH agent and AWS tools.

## Build

**SSH** with `russh`
- Reads `~/.ssh/config` for host aliases, user, port, key and `ProxyJump`. An empty user or port 0 in the route means "use the config".
- Refuses to connect when the config needs `ProxyCommand` or a `Match` we do not check, such as `Match exec`. Both would mean running a command, and skipping them could reach the wrong host.
- `Match user` and `Match host` see the user asked for and the expanded `HostName`, as in OpenSSH.
- Uses only the first `IdentityFile`.
- Signs in with the SSH agent, then the key file. A key with a passphrase returns `KeyNeedsPassphrase`. The form passes the answer to `Tunnels::unlock_key`, once per app run.
- Checks `known_hosts`. An unknown host returns `TunnelError::UnknownHost(HostKey)`. The form shows `HostKey::fingerprint()` and, if accepted, passes the key to `Tunnels::trust_host`. Each `ProxyJump` host is checked too. A changed key is refused with no way to skip it.
- `HostKeyAlias` replaces the host and port in `known_hosts`. Files named by `UserKnownHostsFile` are read as well as the default file, and missing ones are skipped. Accepted keys always go to the default file. A path we cannot work out, such as `${VAR}/hosts`, is refused, because skipping it could hide a changed key.
- Known limit: accepting a key checks the default file again, but not the files named by `UserKnownHostsFile`.
- Listens on `127.0.0.1:0` and forwards each connection, up to 64 at once.
- Keepalive every 15 s. When the link drops, `Tunnel::closed()` resolves.

**SSM** by running `aws ssm start-session`
- Port `dbflux_ssm/src/process.rs` to `tokio::process`, with `kill_on_drop`.
- Build the parameters with `serde_json`, not `format!`.
- Check for `session-manager-plugin` before starting. Missing is `MissingTool("session-manager-plugin")`.
- Ready when the local port accepts a connection, checked every 200 ms for up to 30 s. The same limit covers opening an SSH tunnel. If the process exits first, fail at once.
- Expired session in the output becomes `AwsSessionExpired`.
- Start it in its own process group and stop the group. `aws` starts the plugin as a child, which otherwise stays running. Kill the group before collecting its first process, so the id cannot belong to something else by then.
- Known limit: another local program could take the port before the plugin does and be taken for the tunnel. Verified TLS to the database protects against that. T28 checks what `aws` does when it cannot take the port.

## Done when

- [ ] SSH test against an OpenSSH container: agent key, file key, unknown host, changed host key.
- [ ] SSM test with a fake `aws` script: ready, slow, exits early, expired session, missing plugin.
- [ ] After dropping an SSM tunnel, no `session-manager-plugin` process is left. The fake script starts a child to prove it.
