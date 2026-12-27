# T25 Agents page and connect sheet

**Needs:** T15, T23. **Owns:** `crates/app/src/agents/`.

**Mock-ups:** `07-connect-agent.webp`, `08-agents.webp`.

## Build

- **Connect sheet**: name, who signed it, what started it, its path, connections to tick. Development ticked, staging and production not. One line says what the levels mean for the ticked connections.
- An Unverified agent says so in amber: "Unverified. Access is tied to this exact file and ends when it changes." For a script that also means its interpreter. Allow is not the default button there.
- The sheet also says that access covers every program the agent runs and, for a script, that access is weaker than for a signed agent. See the known limits in [02-security.md](../02-security.md#how-it-works).
- The answers are Allow, Block and "Not now" (`esc`), which answers nothing: the program goes on waiting, and a line on the Agents page opens the sheet again. Allow has no shortcut: a click, or `⇥` and then `↵` or `Space`.
- An answer is for what was on the screen. When a ticked connection was changed since, nothing is saved, the sheet stays, and the connection loses its tick. The same goes for a level on the Agents page.
- With no window open, the sheet opens in its own small window after a notification.
- The sheet can close by itself: when the program that asked disconnects, after ten minutes, and when all agents are paused. The next one can appear right after it, so ignore input for the first 500 ms, also when its window comes to the front, as on the approvals page. Every key and click in that time starts it again, also those that do nothing. Afterwards ticks, arrows and the path work at once, and only an answer needs 500 ms without a key or click before it. After Block, "Not now" or no answer, nobody is asked about the same program for ten minutes, and the same goes for a program that leaves twice within a minute while its sheet is open. `PendingConsent::appears` says when a sheet must not open by itself, because too many before it were not answered.
- **Agents page**: agents with identity, how many connections, last used. The panel edits its connections, shows temporary access with Stop, and Remove. Last used is right to the hour, and has an area of its own in the store's announcements (`AgentUse`).
- The panel says “May change data until 14:30” or “May read and change data until 14:30” when Read is set to Ask. For a separately saved reader, it names the writer and includes reads only when the reader already allows them.
- Blocked agents are in a closed section with Unblock.
- **What agents can do**: connections by folder against Read, Change data and High risk, each set to Allow, Ask or Deny. Saves at once. Setting Production to Allow for Change data or High risk asks to confirm. Any change to a connection's levels ends the temporary access to it, for all agents.
- Start the broker, and serve agents with `serve_agents` until the app quits. Call `LinkServer::bind` inside the Tokio runtime, before the first window opens, because it touches the disk.
- "Connect an agent" shows the command for Claude Code, Codex and Cursor, with a copy button and an Install button. `Install::plan` of the library `datawicket_mcp` gives the change to show, and `Change::apply` makes it. The first only reads, the second writes a file or runs a program, so call both away from the UI thread. Show the whole `description`. It and `InstallError::NotPutBack` can hold keys from an old entry, so never log them. One install at a time. Quit waits while one runs, and until the person has closed an old entry that could not be put back. Find `claude` and `codex` with `find_tool`, because an app started from Finder has a short `PATH`.
- `Broker::expired_sessions` says when an agent needs the user to sign in to AWS. Show it as a notification with the button, for example "Claude Code needs you to sign in to AWS (reader)". It comes at most once every ten minutes for a profile. The same notification then offers to cancel, and says when the sign-in failed.
- "Pause all agents", with a bar across the page while paused. Say that it also ends all temporary access, which does not come back afterwards.
- Rows that failed their seal check say "This access was changed outside DataWicket" and offer to set it again. For an agent that means removing it, so that it is asked about again: nothing in its row can be trusted.
- No rule editor, conditions or extra settings.

## Done when

- [ ] Both match the mock-ups in both themes.
- [ ] Unticking a connection stops a running agent query on it.
- [ ] The whole page works from the keyboard.
