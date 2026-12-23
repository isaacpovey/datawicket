# T15 Sidebar, folders and connection form

**Needs:** T08, T14. **Owns:** `crates/app/src/{sidebar,connection_form}/`.

**Mock-ups:** `09-new-connection.webp`, `12-new-connection-atlas.webp`, and the sidebar in every screen.

## Build

**Sidebar**, as in "Connections" in `03-ui.md`
- Folders with collapse, nesting, rename in place, drag to reorder and move.
- Connection rows use `ConnectionLabel`. Opening one lists tables or collections, with estimated counts, below it.
- Long lists are virtual. Typing while the sidebar has focus filters them.
- Row states: closed, opening, needs AWS sign-in (click to sign in), failed (reason on hover), changed outside DataWicket (can only be deleted).
- First run shows one action: add a connection.
- Panel sizes, window position and the tab in front are saved in the store and restored at launch. The shell already sends every change to a `watch` channel, and T16 saves the open tabs from it.

**Form**
- Pasting a URL fills in the fields and picks the engine. A pasted password goes to its own field and disappears from the URL.
- Fields come from `EngineDescriptor`: sign-in methods and routes the engine does not offer are not shown. Combinations that `validate` refuses are disabled with the reason.
- AWS IAM: pick from the profiles in `~/.aws`. The region is filled in from the host and says so.
- SSM: bastion instance id, using the same AWS profile unless changed.
- Production is preselected when the host or name contains `prod`.
- "Test" shows the steps from T14. An expired session shows "Sign in to AWS" and carries on by itself after signing in. An unknown SSH host shows its fingerprint and asks. A missing tool shows the install command.
- Editing a connection uses the same form.

## Done when

- [ ] Both forms and the sidebar match the mock-ups in both themes.
- [ ] Unit tests: each URL shape fills in the right fields, and which choices are disabled.
- [ ] Making, testing, saving, moving and deleting a connection works with the keyboard alone.
- [ ] Quitting and opening the app again brings back its tabs, panel sizes and window position.
- [ ] No password appears in the database file or the logs (search both in a test).
