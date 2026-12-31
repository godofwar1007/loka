---
name: formal-verify
description: Opt-in lightweight formal verification and behavioral spec-audit workflow for risky stateful, concurrency, auth, migration, or parser changes on any coding CLI in Loka.
---
# Formal verification and spec audit

Prove the few invariants that really matter on risky changes, without slowing down ordinary work. This workflow is strictly opt-in and works across every coding CLI in Loka (Claude, omp, Codex, Cursor, OpenCode).

Never use interactive CLI pause tools like `AskUserQuestion`. Resolve ambiguous product rules with your owner first via Loka's `ask` action (with `clarify_request: true` before big work) or record missing owner decisions cleanly. Never formally prove a guess.

## Decision gate: when to use vs skip

| Use `formal-verify` | Skip `formal-verify` |
|---|---|
| State machines, lifecycles, retry/cancel/merge transitions | Static UI layout, styling, or copy polish |
| Stateful UI races (optimistic updates, focus/modal/tab/stream interleavings) | Docs, release notes, and changelogs |
| Concurrency, locks, leases, queues, idempotency | Simple CRUD endpoints or straightforward forms |
| Auth, permissions, access control, tenant isolation, sandboxing | `quick` tasks and small low-risk bug fixes |
| Data migrations, schema constraints, billing/ledger math | Exploratory spikes and prototypes |
| Parsers, serializers, policy or guard decision tables, distributed/infra protocols | One-off scripts with no shared invariants |

If the task belongs in the right column, stop here and run normal focused tests instead.

## 5-step verification workflow

1. **State 3 to 6 plain-English invariants and list the TCB.**
   Write 3 to 6 concrete invariants that must hold across every reachable state or input (for example: "A cancelled task never resumes or auto-merges", "Every merge requires an approving review on the exact pinned head SHA and a `OPEN` state allowlist"). In the same short block, list the **Trusted Computing Base (TCB)**: every external boundary assumed rather than proven (database durability, OS sandbox, upstream CLI JSON shapes, GitHub API enforcement, network). If a product rule is ambiguous, ask your owner before encoding it.

2. **Pick the lightest tool that proves the invariants.**
   - **Tier 1a (default, zero extra installs):** exhaustive state-space BFS or property tests (`proptest`, `fast-check`, `hypothesis`) written in the repo's native language and run via the repo's native test runner (`cargo test`, `node --test`, `pytest`). Use this for backend state machines, lifecycle transitions, queues, and stateful UI reducers/controllers.
   - **Tier 1b (zero-config solver when `z3` is installed):** a small standalone Z3 SMT-LIB2 (`.smt2`) check for policy tables, permission/access matrices, fail-closed guards, or arithmetic invariants.
   - **Tier 2 / Tier 3 (only when already in the repo or explicitly requested):** Quint, Kani, TLA+, Verus, Dafny, Lean, or `githubnext/pdd-kit`. Never install heavy verifier toolchains unless the owner asks for them.

3. **Prove non-vacuity with SPOTs, Refuted Twins, and targeted mutations.**
   A passing proof over a broken spec proves nothing. Before trusting a green verifier:
   - **SPOTs (Single Point of Truth positive cases):** assert at least one concrete valid scenario succeeds, proving the spec is not vacuously unsatisfiable.
   - **Refuted Twins:** write at least one deliberately invalid twin scenario and confirm the verifier rejects it with a concrete counterexample.
   - **2 to 5 targeted mutation checks:** temporarily mutate real guards or spec clauses (flip `<` to `<=`, drop a guard, turn an allowlist into a blacklist, skip a lock or state check), confirm the verifier catches every mutation, then revert the mutations.
   - **Model-to-code alignment:** when using a separate model (Z3 or standalone BFS), replay real code test traces or concrete fixture inputs against the model so the model cannot drift from the implementation.

4. **Attach a reproducible `verify_command`.**
   Set `verify_command` on the task (works on any opt-in task, regular or persistent) to the exact deterministic command that runs the check (for example `cargo test --locked state_machine_bfs` or `z3 specs/pr_actions.smt2`). Loka's runner executes `verify_command` independently inside its secret-stripped sandbox after work finishes and fails closed if it exits non-zero, preventing clean completion or guarded PR auto-merge.

5. **Report using the 4-label evidence taxonomy.**
   In `submit_report.checks` (and a Pages `Table` card via `write_report` only for major audits or designs), classify every property honestly with one of four labels:
   - **Proven**: exhaustively verified over all symbolic inputs or all reachable states within explicitly stated bounds.
   - **Tested**: verified by sampled property tests, unit/integration tests, or concrete traces.
   - **Trusted**: assumed at a named TCB boundary, not proven.
   - **Not applicable**: explicitly outside the spec's scope.

## Reviewer spec-audit rubric

When reviewing a change that uses formal checks (ideally on a different model family than the author), group findings by **key behavioral execution flows end to end** instead of isolated file hunks, and run this audit:

1. **Output-to-input relation:** does each postcondition tie the output to the actual input, not just non-emptiness or type?
2. **Error, empty, and unexpected paths:** are empty, zero, max, malformed, and unexpected states specified with fail-closed allowlists rather than blacklists?
3. **Unchanged frame:** does the spec assert what must remain untouched?
4. **Precondition tightness:** are preconditions no stronger than what real callers actually guarantee?
5. **Call chaining:** do postconditions of step A satisfy preconditions of step B across multi-step flows?
6. **Trusted boundary honesty:** are TCB seams (zero/empty/max/error/untrusted payloads, external CLI output) named and handled safely?
7. **Refuted twins and mutations:** do the refuted twins actually fail and would a dropped guard break the verifier?
8. **No hidden escapes:** confirm zero unreviewed `assume`, `admit`, `sorry`, `kani::assume`, skipped assertions, or narrowed test domains.

Always re-run the verifier command independently inside the cold review checkout. Never rely on claimed pass output in a report alone.
