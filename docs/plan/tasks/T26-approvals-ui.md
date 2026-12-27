# T26 Approvals and background use

**Needs:** T16, T23. **Owns:** `crates/app/src/{approvals,menu_bar}/`.

**Mock-ups:** `06-approvals.webp`, `11-approval-app-closed.webp`.

## Build

- **Approvals page**: waiting requests with time left, and earlier decisions from today.
  - Earlier decisions come from `approvals`, denials by rule included. They cannot be shown with what came of them after a restart: `history` does not say which request a run belongs to, and `approvals` has an id for each question. Showing it needs the request's id in both tables. Of a source that was denied by rule, `approvals` has only the first 4 KiB.
- Request detail: connection, risk, plain title ("Claude Code wants to update 1,284 rows in orders"), the reason marked as the agent's words, the full source with highlighting, facts, why it asked, and what will change.
- A question appears at once, and the previews of its operations are added as they arrive, within 5 s. The buttons do not wait for them. For each operation, tell "still counting", "failed", "not counted" and "depends on what comes before" apart. None of them is a zero.
- A count is true for the moment it was made. Show when that was ("1,284 rows, counted 3 minutes ago"), because the app does not notice changes made elsewhere. One marked `OutOfDate` was made before or while something in the app ran that may have changed data. Do not show its number as the answer: say "Out of date. Data on this connection may have changed since", with the old count below it, greyed. It is not counted again. The title must not use such a number either.
- A count that is `WhenCounted` may not hold: show the number and when it was counted, and next to it "The filter can match other rows when it runs". In a calm tone, because `now()` in a filter is common. The title has no number then.
- A sample marked `TooLarge` was left out for its size. Say so, or it looks as if nothing matched.
- When `complete` is false, as for any MongoDB script, the operations are a guess. Say "This script may do more or less than this".
- The first operation of a script is the script itself, and the only one that is counted. That gives a number only when the script is a single change that is written out, so only then can the title have one. Those marked `Named` are changes that its text names. List them under "The script names these changes", as the console's own question does. Next to them there is no "not counted": say once that what a script changes is only known when it runs. Their source stops at 1 KiB, because all of it is in the script above.
- Show the database that the request uses: the connection's own, or the default from `EngineDescriptor::databases` when it has none. A MongoDB script can still go to another one with `db.getSiblingDB`.
- Beside the buttons, outside the part that scrolls, say what an approval covers: the source, once, up to the highest risk shown. It does not cover only the operations that are listed. Any other operation up to that risk runs without another question.
- A read that was already running when the question came up is started again from the beginning after the approval.
- Show the operation that needs the approval even when the script was already asked about. One marked `Cut` is longer than what is shown, so say so. The script itself is always whole.
- The source is never cut. A long one scrolls, and the button stays off until you have scrolled to the end.
- Invisible and right-to-left control characters are shown as visible codes, in the source, the reason and the agent's name. The last two are the agent's own words too. A tab at the start of a line shows as four spaces. Anywhere else it shows as its code, because it can look like nothing.
- Words that are written from right to left stand in the order in which they run, also where a line wraps. Left to itself, text layout can swap two values around the code between them. `crates/app/tests/reading_order.rs` checks this with the layout of macOS.
- A source that a highlighter can read in another way than the server has no colours, such as one with `\`, `$$` or a comment inside a comment. For SQL its comments and texts have to be where our own scan finds them. A script has none when it has the words `yield` or `await`, which can be names there, or when the highlighter does not understand it. A colour must not make something that runs look like a comment.
- Buttons: Reject with an optional note of at most 1,000 characters, Allow changes for 1 hour (only for Change data), Run once. Where Read is set to Ask, the second one says "Allow reads and changes for 1 hour", because it covers both. With a separately saved reader, the button and the Agents page name the writer. They include reads only if the writer asks for reads and the reader already allows them. A writer grant never overrides the reader’s rules. Off for the first 500 ms, also after a dialog or a sheet that lay over the page has come or gone.
- All three buttons are in full view in the smallest window with the sidebar and the panel open. When there is no room beside the list, it goes above the request and shows only what waits.
- After approving, the result appears in place.
- **Small window** for when no window is open: same content without the preview table, the note and the 1 hour button, and with "Open in DataWicket".
- The one-time notice when the last window closes, with "Quit instead", as in "Background use" in `03-ui.md`.
- Notifications, menu bar count and menu, as in "Background use" in `03-ui.md`. The notification shows a summary and never the values.
- An expired or decided request updates everywhere at once, and its notification goes away. When the app quits, all of them do.
- A title or a notification names a statement only when no other one has the same highest risk.
- Launch at login through `objc2-service-management`, offered once after the first agent is approved.

## Done when

- [ ] Both match the mock-ups in both themes.
- [ ] With the app closed: an agent asks, the app starts in the background, the notification appears, approving from the small window returns the rows to the agent, and no Dock icon stays behind.
- [ ] Two requests at once, one expiring while open, both behave.
- [ ] Unit tests for titles and for showing control characters.
