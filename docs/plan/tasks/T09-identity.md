# T09 Agent identity, socket and bridge

**Needs:** T01. **Owns:** `crates/link`, `crates/mcp-bridge`.

## Goal

A program connects to the app's socket and the app knows for certain which agent it is. Read "Agent identity" in `02-security.md`. `spikes/identity` is the working starting point.

## Build

- `LinkServer::bind()`: socket in the folder from `confstr(_CS_DARWIN_USER_TEMP_DIR)`, mode 0600. Replace a leftover socket only if nothing answers on it.
- `identify(stream) -> Result<Caller, IdentityError>`, following steps 2 to 5 in `02-security.md`. `Caller` and `AgentIdentity` are in `datawicket-core`.
- `signer` is the certificate's organisation ("Anthropic PBC"). `started_by` is the next app above the agent and is shown but never trusted.
- Friendly names for a few known agents (`com.anthropic.claude-code` is Claude Code, `codex` from team `2DC432GLL2` is Codex). Otherwise use the program's file name.
- For an interpreter, find the script from its arguments (`KERN_PROCARGS2`). No script found is refused.
- Close the connection when the agent process exits (`kqueue`, `EVFILT_PROC`).
- `datawicket-mcp`: connect, copy bytes both ways, exit when either side closes. If nothing is listening, run `open -g -b <bundle id> --args --background` and retry for 10 s. Under 200 lines, no Tokio needed.
- All `unsafe` sits in the `platform/macos` module with safe wrappers: processes in `macos.rs`, signatures in `macos/signature.rs`.

## Done when

- [ ] Run from Claude Code and from Codex, it reports the right team and identifier. Paste the output in the PR.
- [ ] A copy of the agent signed ad hoc comes out as Unverified.
- [ ] A Node script comes out as Unverified with the script's path. Editing the script file does not match the old grant (`ScriptIdentity` has its hash).
- [ ] A program that connects to the socket directly, without the bridge, is refused. If it turns into the bridge right after connecting it may be accepted, but it gets only what turning into the bridge first would have given it. See the known limits in `02-security.md`.
- [ ] Identification takes under 50 ms.
