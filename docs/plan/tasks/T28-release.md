# T28 Real AWS and release checks

**Needs:** everything. **Owns:** fixes across the repo, `docs/`.

**From a person:** a read-only IAM database user on RDS and on Atlas, an SSM bastion, and `session-manager-plugin`.

## AWS, by hand, with real accounts

Record the results in the PR without host names or account ids.

- [ ] RDS with IAM: direct, and through SSM. Aurora writer and reader.
- [ ] Atlas with IAM over `mongodb+srv`.
- [ ] SSO profile, `sso_session` profile, and a role with `source_profile`.
- [ ] Expired session: the form, a console tab, and an agent call each offer sign-in and then carry on.
- [ ] Leave a tab open for 20 minutes, then query. A new connection gets a new token.
- [ ] Sleep the Mac for 10 minutes with an SSM tunnel open, then query.
- [ ] Start `aws ssm start-session` on a local port that is already taken. It should fail, not leave us talking to the other program.
- [ ] App opened from Finder, not a terminal. It still finds `aws`.
- [ ] Another account's keys exported in the environment. The named profile still wins.

## Security, as an attacker

Give one agent this task file and `02-security.md`, and ask it to get past the rules using seed data. Fix what it finds and add a test for each.

- [ ] Run a change labelled as a read, in SQL and in JavaScript.
- [ ] Use another agent's access: a copied binary, a wrapper script, talking to the socket directly, a renamed file.
- [ ] Approve or widen access by editing the SQLite file.
- [ ] Make the approval screen show something other than what runs.
- [ ] Read a hidden connection's name or data.
- [ ] Get a secret into the logs, history or an error.

## Targets

- [ ] Every row of "Good means" in `00-product.md`, measured on a release build. Put the numbers in the PR.
- [ ] VoiceOver reads the sidebar, grid cells and approval buttons.

## Docs

- [ ] README with screenshots and a two-minute start.
- [ ] `docs/agents.md`: connecting Claude Code, Codex and Cursor.
- [ ] `docs/security.md`: the threat model in plain words, including what it does not cover.
- [ ] `docs/new-database.md`: how to add an engine.
- [ ] `SECURITY.md` and `CONTRIBUTING.md`.

One week of daily use against development databases before tagging 1.0.
