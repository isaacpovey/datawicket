# T26 Approvals and background use

**Needs:** T16, T23. **Owns:** `crates/app/src/{approvals,menu_bar}/`.

**Mock-ups:** `06-approvals.webp`, `11-approval-app-closed.webp`.

## Build

- **Approvals page**: waiting requests with time left, and earlier decisions from today.
- Request detail: connection, risk, plain title ("Claude Code wants to update 1,284 rows in orders"), the reason marked as the agent's words, the full source with highlighting, facts, why it asked, and what will change.
- The source is never cut. A long one scrolls, and the button stays off until you have scrolled to the end.
- Invisible and right-to-left control characters in the source are shown as visible codes.
- Buttons: Reject with an optional note, Allow changes for 1 hour (only for Change data), Run once. Off for the first 500 ms.
- After approving, the result appears in place.
- **Small window** for when no window is open: same content without the preview table, and "Open in DataWicket".
- The one-time notice when the last window closes, with "Quit instead", as in "Background use" in `03-ui.md`.
- Notifications, menu bar count and menu, as in "Background use" in `03-ui.md`. The notification shows a summary and never the values.
- An expired or decided request updates everywhere at once, and its notification goes away.
- Launch at login through `objc2-service-management`, offered once after the first agent is approved.

## Done when

- [ ] Both match the mock-ups in both themes.
- [ ] With the app closed: an agent asks, the app starts in the background, the notification appears, approving from the small window returns the rows to the agent, and no Dock icon stays behind.
- [ ] Two requests at once, one expiring while open, both behave.
- [ ] Unit tests for titles and for showing control characters.
