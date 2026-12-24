# T23 Broker and approvals

**Needs:** T09, T11, T13, T14, T29. **Owns:** `crates/runtime/src/broker/`.

## Goal

The one place that decides whether an agent's request runs. Read all of `02-security.md`. No UI and no MCP here; both call this.

## Build

```rust
pub enum Outcome {
    Done(AgentResult),
    Pending { request: RequestId, expires_at: OffsetDateTime },
    Denied { reason: Reason },
    Rejected { note: Option<String> },
    Expired,
    StoppedPartWay { ran: Vec<Operation>, needs: Box<Operation> },
    Failed(EngineError),
}
```

- `Broker::submit(AgentRequest { caller, connection, source, reason, limits })`:
  1. Find the agent by identity. Unknown waits for consent; blocked fails.
  2. `prepare`, then `Access::decide` for each operation. The strictest wins.
  3. Allow: run with an `AgentGate`. Ask: preview, store, wait up to 50 s. Deny: say why.
- `Broker::result(RequestId, caller)`: only the agent that asked.
- For the UI: a watch of pending consents and approvals, and `decide(...)` for each. `decide` works once per request.
- More than 32 scripts at a time are refused, and scripts of agents and people count together.
- `AgentGate` checks access again for every operation while running, so removing an agent or lowering a level stops a script in progress.
- Catalog and describe calls send fixed commands, which skip the gate. Check that the agent can see the connection and what Read is set to before making one.
- Reads run with `read_only: true` always. Only an approved or allowed change runs without it.
- Previews get a gate that admits Read only, because the preview is shown to the person and never to the agent.
- Temporary grants, pause, 90 and 30 day limits (checked when the agent connects), last used.
- Results are kept in memory for 10 minutes, at most 50 MB in total.
- Every decision goes to `approvals` and every run to `history`.
- At most 4 running requests and 10 waiting per agent. Over that is an error telling it to wait.
- Time comes from a `Clock` in the dependencies, so tests can move it.

## Done when

- [ ] Tests with a fake engine for every `Outcome`, expiry, pause, removal mid-run, and double approval.
- [ ] The source that runs is the stored one. Nothing sent after the request can change it.
- [ ] A script that stops after changing data gives `StoppedPartWay` and no approval.
- [ ] An `Unverified` agent whose file changes is unknown again.
- [ ] Restarting the app clears pending requests and temporary grants, and keeps agents.
