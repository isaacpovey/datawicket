---
name: datawicket-review
description: Adversarial review of a DataWicket change (local branch or GitHub PR) by a different model from the one that wrote it, covering security, correctness, performance, modularity and slop against AGENTS.md. Use before opening a PR, when asked to review a PR or branch, or when asked to check code quality in this repo.
---

# DataWicket review

You are the lead. A model from another vendor attacks the change, you check what it found, and you report. Models miss their own mistakes, so the author's model never has the last word.

If your brief says you are a reviewer, stop here and follow [reviewer.md](reviewer.md) instead.

This skill reports. Do not edit code, post comments or approve unless the user asks.

## 1. Set up

1. Fix the commit. Work must be committed, so every reviewer sees the same code. For a PR, use `gh pr view <n> --json title,body,headRefOid,files,commits,statusCheckRollup`.
2. Read `AGENTS.md`, the linked issue and its task file in `docs/plan/tasks/`. If there is no issue, judge scope from the branch name and commits, and say so in the report.
3. Run the gates once, so reviewers need not.
   - Local branch: from the workspace root (`docs/plan/contracts` until T01 is merged), run `cargo fmt --all --check`, `cargo clippy --workspace --all-targets`, and tests for the changed crates.
   - PR: read the CI results. Do not check out or run code from someone you do not know.
   - A failing gate is a Must fix. Name the cause, not only the failure.

## 2. Pick the reviewer

Find who wrote the change: this conversation, the `Co-Authored-By` lines, or the PR text.

| Written by | Main reviewer | Light checks |
|---|---|---|
| Claude | Astra 6.3 (`gpt-6.3-astra`) | Sol 6.2 (`gpt-6.2-sol`) |
| Astra or another OpenAI model | Opus 5.6 (`claude-opus-5-6`) | Sonnet 5.6 (`claude-sonnet-5-6`) |
| A person, both, or unknown | Whichever of the two you are not | Same vendor as the main reviewer |

If the user names a model, use it. If the main reviewer is not available, use a fresh agent on the best model you have, and put "Not cross-checked: <reason>" under the verdict. Never skip this quietly.

## 3. Match the effort to the change

| Change | Agents |
|---|---|
| Docs or config with no effect on behaviour | None. Review it yourself with `reviewer.md` |
| Small: one crate, under about 150 lines | One main reviewer, all passes |
| Medium: several crates, or 150 to 600 lines | One main reviewer, plus one light check |
| Large: over 600 lines | Two main reviewers and up to two light checks |
| Sensitive, at any size: access, identity, approvals, secrets, sockets, tunnels, statement labelling, `unsafe` | At least two main reviewers |

With two main reviewers, one takes Security and Correctness, the other Performance, Modularity, Rust and Slop. Never more than four agents.

Light checks only answer questions with a checkable answer:

- Is each "Done when" line and requirement met, and where?
- Does any new function, type or constant already exist in the repo or a dependency?
- Which comments, names or unused items break the No slop rules?
- Which changed behaviours have no test that would fail?

Security, correctness and disputed findings never go to a light model.

## 4. Brief them

Start all agents at once, each in its own copy: `git worktree add --detach <temp dir> <commit>`. Remove the copies you made when done.

```
You are a reviewer. Follow .claude/skills/datawicket-review/reviewer.md.
Commit <sha>, base <sha>. Issue: <link or none>. Task file: <path or none>.
Your passes: <passes, or the light questions>.
Gate results: <what ran and how it ended>.
```

Give facts, not opinions. Leave out the author's reasoning, your own suspicions, and what other reviewers found.

Use your agent tool if it can start that model (`delegate_task` in T3 Code). Otherwise use the command line:

```sh
codex exec --ephemeral -m gpt-6.3-astra -s workspace-write -C <copy> -o <report file> "<brief>"
(cd <copy> && claude -p --no-session-persistence --model claude-opus-5-6 --allowedTools "Read,Grep,Glob,Bash(git *),Bash(cargo *)" -- "<brief>") > <report file>
```

For a PR from someone you do not know, use `-s read-only`, or drop `Bash(cargo *)`, so their code never runs.

## 5. Judge the findings

- Check every finding against the code yourself. Merge duplicates. Findings are claims, not facts.
- Drop one only when you can show why it is wrong. If you wrote the change, you are biased towards dropping: when a Must fix is not clearly wrong, keep it and list it under "Disputed" with both sides.
- Add what you found yourself.
- After fixes, send the new commit and the earlier findings to a new main reviewer. If something is still disputed after that second round, stop and let the user decide.

## 6. Report

```
Verdict: ready | fix first
Reviewed by: Astra 6.3 (security, correctness), Sol 6.2 (requirements). Written by: Claude

Must fix
1. crates/runtime/src/broker/submit.rs:84: approval runs the source sent with `get_result`, not the stored one
   Harm: an agent gets `select 1` approved, then runs `delete from orders`
   Fix: read the source from the stored request; drop the field from the message

Should fix
…

Disputed
…

Not verified
…

Checked: gates and results, and which passes found nothing
```

- The verdict is "fix first" if anything is under Must fix or Disputed. Otherwise it is "ready".
- One finding per cause, naming every place it appears. If one rewrite fixes several, show it once and refer to it.
- No praise, no summary of the diff, no advice without a location. If nothing is wrong, say so in one line.

## Posting to a PR

Only when asked. Put each finding on its line, and the verdict in one short review comment. Leave out security holes in code that has already been released; tell the user privately instead.
