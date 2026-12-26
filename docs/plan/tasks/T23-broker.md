# T23 Broker and approvals

**Needs:** T09, T11, T13, T14, T29. **Owns:** `crates/runtime/src/broker/`.

## Goal

The one place that decides whether an agent's request runs. Read all of `02-security.md`. No UI and no MCP here; both call this.

## Build

```rust
pub enum Outcome<F = Failure> {
    Done(Arc<AgentResult>),
    Pending { request: RequestId, expires_at: OffsetDateTime },
    Running { request: RequestId },
    Denied { reason: DenyReason, changes: Changes },
    Rejected { note: Option<String> },
    Expired,
    StoppedPartWay { changes: Changes, needs: Box<Operation> },
    Failed { error: F, changes: Changes },
}
```

`Changes` lists what the run may have changed, each as done or as "may have run". It comes from what the gate let through, because events can get lost when a run is cut off.

- `Broker::client(caller)` gives an `AgentClient` that lives as long as the agent's connection. Dropping it stops what runs for the agent, also after `Running`. A run that the person approved goes on, and so does a question.
- `AgentClient::submit(AgentRequest { connection, source, reason, limits, answer_by })`, where `answer_by` can only make the wait shorter:
  1. Find the agent by identity. Unknown waits for consent; blocked fails, also while agents are paused.
  2. `prepare`, then `Access::decide` for each operation. The strictest wins.
  3. Allow: run with an `AgentGate`. Ask: show the question, then count what it would change, and wait up to 50 s. Deny: say why.
  4. A run that takes longer than the 50 s gives `Running`, and `result` waits for the rest.
- `AgentClient::result(RequestId)`: only the agent that asked, and only while it may see the connection. Waits up to 50 s and never opens a connect sheet.
- For the UI: a watch of pending consents and approvals, and `decide(...)` for each. `decide` works once per question. A question has its own id, because one request can lead to a second one when a script does more than was approved.
- A question is shown before anything is counted for it. Otherwise an agent could learn about data from how long the counting takes, leave, and nobody would know. The previews of ten operations are added as they arrive, for 5 s together. Whatever is not a plain read is counted first, or ten times `select 1` in front would hide what a change does. The person may answer before the previews are there. The rest are marked as not counted, and so is an operation whose source was cut at 64 KiB.
- Of a MongoDB script, only the whole is counted, and that gives a number only when the script is a single change that is written out. The changes that its text names are listed as `Named`, without a count. A loop can run one many times, functions change the order, and calls on the same collection are listed once, so a count would be a guess, and an agent could make it say 0.
- A run and its previews always use the same database: the connection's own, or the engine's default when it has none. An agent cannot choose one yet. If that comes, the choice belongs in `StoredRequest`, so that the question shows it.
- A count goes stale while its question is open. Every run and edit that may change data tells so before and after, whoever started it, and the counts of all open questions on that connection are then marked as out of date. Nothing is counted again. Each count has the time when it began, because nobody notices changes made outside the app. A read that changes data through an operator or a cast is not noticed either.
- Sample rows are left out when all of a question's together take more than 1 MiB, and marked as such. A question also says when its operations are a guess, as for any script.
- A request holds for the connection as it was when the agent asked. Any change to it but its place in the sidebar ends the request, also while it runs.
- More than 32 scripts at a time are refused, and scripts of agents and people count together.
- `AgentGate` checks access again for every operation while running, so removing an agent or lowering a level stops a script in progress.
- Catalog and describe calls send fixed commands, which skip the gate. Check that the agent can see the connection and what Read is set to before opening it, again before making one, and again before answering. At the end, also check that the saved connection is still the one that was asked, or the answer could be about another database. These calls and the list of connections count as running requests.
- Reads run with `read_only: true` always. Only an approved or allowed change runs without it.
- A run takes 5 minutes at most. Once that is over the answer is the timeout, whatever the engine says afterwards. When the engine loses the connection, or does not confirm within ten seconds that the run stopped, the answer also says that it may still be running. That also goes for a run that was stopped because its access changed. A source is 1 MiB at most, with 1,000 operations at most. That number is for what is known before the run. A MongoDB script counts as one, and one more for each different change that its text names. While it runs it may send any number, because stopping it at a count would leave half of its changes. What is kept of a run has a limit instead: 100 changes with 1 KiB of source each, then only their number. A reason has 1,000 characters at most, and so has the note of a rejection.
- Agents get an `AgentFailure`: what the server said about their own statement or about an object that does not exist, and of anything else only the kind. An engine connects again whenever it needs to, so before anything of the agent was sent, any other error with a code counts as one about connecting. Host names, key files and AWS profiles stay with the person, who gets the `Failure`.
- Previews get a gate that admits Read only, because the preview is shown to the person and never to the agent.
- Temporary grants, pause, 90 and 30 day limits (checked when the agent connects). Last used is written at most once an hour. The limits are looked at in memory first, so a call that one refuses neither reads nor writes the store.
- "Allow changes for 1 hour" also allows reads where Read is set to Ask, because it allows everything up to Change data.
- Pausing all agents deletes all temporary grants, and so does ending the pause, for one that was being saved. Changing the levels of a connection deletes those for it.
- One connect sheet at a time. It stays open for as long as a program that asked is connected, also after its call gave up, and closes when the last one leaves. The next sheet is held for the program that was turned away first, for one minute. Otherwise the same program could take every turn. After three in ten minutes that were not answered, `PendingConsent::appears` says that the next ones wait on the Agents page, whatever program asks. After one was refused or ran out, nobody is asked about the same program and script for 10 minutes, also when its file changed.
- Results are kept in memory for 10 minutes, at most 50 MB in total. Whoever waits gets the result first. One that nobody was asked about, and that the waiting call handed over, is not kept and pushes out no other.
- Every answer of the person, every question that expired and every denial goes to `approvals` before anybody hears of it. When that fails, the request fails and nothing runs. Every run also goes to `history`, but only when it ends. A run that the rules allow has happened by then, so there it can be missing.
- Of a source that was denied by rule only the first 4 KiB are written down. Nobody read it, and an agent can send as many as it likes. A call that is refused before its source was read, such as from a blocked agent or for a hidden connection, is not a decision and is not written down.
- At most 4 running requests per agent, and 10 running and waiting together. A call that waits for the connect sheet counts as running. At most 10 calls of `result` at once. Over that is an error telling it to wait.
- Time comes from a `Clock` in the dependencies, so tests can move it.

## Done when

- [ ] Tests with a fake engine for every `Outcome`, expiry, pause, removal mid-run, and double approval.
- [ ] The source that runs is the stored one. Nothing sent after the request can change it.
- [ ] A script that stops after changing data gives `StoppedPartWay` and no approval.
- [ ] An `Unverified` agent whose file changes is unknown again.
- [ ] Restarting the app clears pending requests and temporary grants, and keeps agents.
