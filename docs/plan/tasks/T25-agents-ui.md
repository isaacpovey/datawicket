# T25 Agents page and connect sheet

**Needs:** T15, T23. **Owns:** `crates/app/src/agents/`.

**Mock-ups:** `07-connect-agent.webp`, `08-agents.webp`.

## Build

- **Connect sheet**: name, who signed it, what started it, its path, connections to tick. Development ticked, production not. One line says what the levels mean for the ticked connections.
- An Unverified agent says so in amber: "Unverified. Access is tied to this exact file and ends when it changes." For a script that also means its interpreter. Allow is not the default button there.
- The sheet also says that access covers every program the agent runs and, for a script, that access is weaker than for a signed agent. See the known limits in [02-security.md](../02-security.md#how-it-works).
- With no window open, the sheet opens in its own small window after a notification.
- **Agents page**: agents with identity, how many connections, last used. The panel edits its connections, shows temporary access with Stop, and Remove.
- Blocked agents are in a closed section with Unblock.
- **What agents can do**: connections by folder against Read, Change data and High risk, each set to Allow, Ask or Deny. Saves at once. Setting Production to Allow for Change data or High risk asks to confirm.
- "Connect an agent" shows the command for Claude Code, Codex and Cursor, with a copy button and an Install button (T24).
- "Pause all agents", with a bar across the page while paused.
- Rows that failed their seal check say "This access was changed outside DataWicket" and offer to set it again.
- No rule editor, conditions or extra settings.

## Done when

- [ ] Both match the mock-ups in both themes.
- [ ] Unticking a connection stops a running agent query on it.
- [ ] The whole page works from the keyboard.
