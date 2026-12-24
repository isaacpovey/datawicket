# T25 Agents page and connect sheet

**Needs:** T15, T23. **Owns:** `crates/app/src/agents/`.

**Mock-ups:** `07-connect-agent.webp`, `08-agents.webp`.

## Build

- **Connect sheet**: name, who signed it, what started it, its path, connections to tick. Development ticked, production not. One line says what the levels mean for the ticked connections.
- An Unverified agent says so in amber: "Unverified. Access is tied to this exact file and ends when it changes." For a script that also means its interpreter. Allow is not the default button there.
- The sheet also says that access covers every program the agent runs and, for a script, that access is weaker than for a signed agent. See the known limits in [02-security.md](../02-security.md#how-it-works).
- With no window open, the sheet opens in its own small window after a notification.
- The sheet can close by itself: when the program that asked disconnects, after ten minutes, and when all agents are paused. The next one can appear right after it, so ignore input for the first 500 ms, as on the approvals page. Blocking or ignoring a program also means that it cannot ask again for ten minutes.
- **Agents page**: agents with identity, how many connections, last used. The panel edits its connections, shows temporary access with Stop, and Remove. Last used is right to the hour, and has an area of its own in the store's announcements (`AgentUse`).
- Temporary access is worded as what it allows: "May change data until 14:30", or "May read and change data until 14:30" where Read is set to Ask.
- Blocked agents are in a closed section with Unblock.
- **What agents can do**: connections by folder against Read, Change data and High risk, each set to Allow, Ask or Deny. Saves at once. Setting Production to Allow for Change data or High risk asks to confirm. Any change to a connection's levels ends the temporary access to it, for all agents.
- Start the broker, and serve agents with `serve_agents` until the app quits. Call `LinkServer::bind` inside the Tokio runtime.
- "Connect an agent" shows the command for Claude Code, Codex and Cursor, with a copy button and an Install button. `Install::plan` of the library `datawicket_mcp` gives the change to show, and `Change::apply` makes it. The first only reads, the second writes a file or runs a program, so call both away from the UI thread. Show the whole `description`. It and `InstallError::NotPutBack` can hold keys from an old entry, so never log them. Find `claude` and `codex` with `find_tool`, because an app started from Finder has a short `PATH`.
- `Broker::expired_sessions` says when an agent needs the user to sign in to AWS. Show it as a notification with the button, for example "Claude Code needs you to sign in to AWS (reader)". It comes at most once every ten minutes for a profile.
- "Pause all agents", with a bar across the page while paused. Say that it also ends all temporary access, which does not come back afterwards.
- Rows that failed their seal check say "This access was changed outside DataWicket" and offer to set it again.
- No rule editor, conditions or extra settings.

## Done when

- [ ] Both match the mock-ups in both themes.
- [ ] Unticking a connection stops a running agent query on it.
- [ ] The whole page works from the keyboard.
