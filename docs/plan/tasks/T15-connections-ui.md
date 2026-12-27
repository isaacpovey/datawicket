# T15 Sidebar, folders and connection form

**Needs:** T08, T14. **Owns:** `crates/app/src/{sidebar,connection_form}/`.

**Mock-ups:** `09-new-connection.webp`, `12-new-connection-atlas.webp`, and the sidebar in every screen.

## Build

**Sidebar**, as in "Connections" in `03-ui.md`
- Folders with collapse, nesting, rename in place, drag to reorder and move.
- Connection rows use `ConnectionLabel`. Opening one lists tables or collections, with estimated counts, below it.
- After a run in the app that may have changed the schema (see T22), an open list is fetched again. Its rows stay until the answer is here, and also when there is none: the connection's row then has the mark of one that failed, and a click tries again. Changes while it is being listed make it list once more afterwards. A script that is left behind, by closing its tab or moving it to another connection, counts as a run that ended. A connection that closed meanwhile is not opened for it. The sidebar asks the server itself, because the names that suggestions and the search share have no counts.
- Long lists are virtual. Typing while the sidebar has focus filters them.
- Row states: closed, opening, needs AWS sign-in (a key on the row, and a line "Sign in to AWS" below it to click), waiting for the browser (a clock, and a line below it that cancels), failed (reason on hover), changed outside DataWicket (can only be deleted).
- First run shows one action: add a connection.
- Panel sizes, window position and the tab in front are saved in the store and restored at launch. The shell already sends every change to a `watch` channel, and T16 saves the open tabs from it.

**Form**
- Access defaults to **Read and write**. Saving **Read only** locks consoles, grid edits and agent operations on the connection. Enabling writes again requires editing the connection.
- Pasting a URL fills in the fields and picks the engine. A pasted password goes to its own field and disappears from the URL.
- Fields come from `EngineDescriptor`: sign-in methods and routes the engine does not offer are not shown. Combinations that `validate` refuses are disabled with the reason.
- AWS IAM: pick from the profiles in `~/.aws`. The region is filled in from the host and says so.
- SSM: bastion instance id, using the same AWS profile unless changed.
- Production is preselected when the host or name contains `prod`.
- "Test" shows the steps from T14. An expired session shows "Sign in to AWS" and carries on by itself after signing in. An unknown SSH host shows its fingerprint and asks. A missing tool shows the install command.
- Editing a connection uses the same form. If an edit would make a saved reader incompatible with its writers, the form lists the affected writers. Select **Use writer** under **Reader** on each to unlink it first.
- A form that was opened before another change to the settings is not saved over them. A new name or folder from the sidebar stays, unless the form changed it too.
- A password only goes to the host, port, user and engine it was given for. When one of them changes, the form asks for it again.
- Quitting waits for a change to a connection, up to five seconds, so that a new password is not left with the old settings.

**Where the mock-ups do not hold**
- "Sign in with" also offers "None". Local databases often need no password.
- Mock-up 12 shows "Atlas cluster found, 3 hosts". A test has no such step: the driver looks the hosts up while it connects. The certificate has its own step instead.
- The AWS profile of a bastion is picked next to the bastion's label.
- A step that has not finished says what it will do, such as "Sign in to MongoDB". The mock-ups already say "Signed in to MongoDB".
- A connection that was saved with a bastion in another region than the database shows both regions.

**Known limit**
- The text box of the component library keeps a typed password as plain text while it is in the box, and does not wipe the memory it frees. The form empties its boxes after a save and when it closes, and undo cannot bring the password back.

## Done when

- [ ] Both forms and the sidebar match the mock-ups in both themes.
- [ ] Unit tests: each URL shape fills in the right fields, and which choices are disabled.
- [ ] Making, testing, saving, moving and deleting a connection works with the keyboard alone.
- [ ] Quitting and opening the app again brings back its tabs, panel sizes and window position.
- [ ] No password appears in the database file or the logs (search both in a test).
