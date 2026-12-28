# Dure: orchestration

## Durable orchestration

For dispatched work, use the separately installed `dure-orchestration` skill
and MCP server. That shared package is the protocol/discovery authority; this
general Dure skill does not duplicate its Message, Decision, cursor, or
completion contract.

- Read work with `orchestration_events_read` from the last acknowledged cursor;
  pass `includeInteractions: true` to get the Messages and Decisions of a
  backlog in the same call.
- Use `orchestration_interaction_get` for the exact service-owned card.
- Open a Message or Decision with `orchestration_interaction_open`.
- Answer a Decision with `orchestration_decision_answer`.
- Finish only through `orchestration_dispatch_complete`, so state, completion
  Message, and audit Event commit together.
- Reuse the same idempotency key and exact generation/session capability after
  an uncertain response.
- Never deliver or answer orchestration by typing into a terminal.

The old `orch` file-mailbox subcommands — `send`, `inbox`, `check`, `ask`,
`task`, `gate`, `dispatch`, `reset` — are retired and fail without reading or
writing `~/.dure/orchestration.json`. When the provider could not connect the
MCP server, `dure orchestration tool <tool-name> '<arguments-json>' --json`
runs the same tool with the same arguments from the shell, including Event
reads that acknowledge the cursor. For raw protocol debugging only,
`dure orchestration invoke <method> '<body-json>' [--backend ID] --json`
calls the same local, SSH, or hosted authority with dotted method names such as
`interaction.get`; it does not move the local cursor checkpoint.

After Resume, use `orchestration_context_get_current` to resolve the current
managed Session. `orchestration_session_unavailable` with `retry_same` means the
backend could not obtain a valid live observation; it does not prove the
Session generation is stale. Retry the same lookup after a timeout or temporary
connection failure. For `hmux_runtime_identity_changed`, restart the Dure app
that owns the backend and reconnect the tools before retrying. For malformed
or inconsistent observations, run `dure diagnostics --json` and include the
`reasonCode` in feedback if the failure persists. Keep Dispatch identity and
cursor checkpoints; do not reset them or create another Run to bypass a refusal.
Actual generation mismatches retain `stale_generation` (or `terminal` for an
exact-session operation) and require resolving the current session again.
`session_agent_binding_missing` means the Session is live but no Agent binds it
as its current Session, so it cannot report yet: a restart that has not
published its binding (`dure runs resume <agent>` shows it and how to finish
it), or a provider started outside a Dure Agent. Resending the same lookup
cannot help. `orchestration_interaction_profile_unsupported` (terminal) means
the agent runs on its Chat runtime, which has no orchestration inbox: report the
result in the conversation instead of restarting or creating another Run.
`session_dispatch_unassigned` on a message to another Session (for
example `dure send --track`) means that Session is live but has not opened its
durable inbox for its current generation; its agent opens one when it resolves
its own orchestration context. Reach it without `--track` meanwhile; resending
the same message cannot help.

## Dispatch deadlines

Use `dure orchestration invoke dispatch.deadline.set '<body-json>' --json`
(or MCP `orchestration_dispatch_deadline_set`) to set one exact dispatch's due
time. Resolve that dispatch's context first; copy its `target`,
`interactionCapability` as `writeCapability`, and `dispatchRevision` as
`expectedDispatchRevision`. Include `schemaVersion: 1`, a unique
`idempotencyKey`, `dueAtMs` as absolute Unix milliseconds, and `changedAtMs` as
the current Unix milliseconds. Explicit `dueAtMs: null` clears the deadline.
Keep the complete body and key unchanged after an uncertain response.

Inspect with `dispatch.deadline.get` (MCP `orchestration_dispatch_deadline_get`):
`{ "schemaVersion": 1, "target": <exact target>, "readCapability": <interactionCapability> }`.
Keep capabilities private. Both operations require backend capability
`orchestration.dispatch.deadline_v1`; an older backend refuses the operation.

The backend checks stored deadlines every five seconds while running and catches
up after restart. An incomplete dispatch, including one blocked on a Decision,
receives one overdue observation per deadline setting. The coordinator receives
a normal informational Message through its existing durable inbox and GUI.
`deadline.overdueEventCursor` identifies the committed overdue event; `null` or
an absent cursor means it has not been recorded. Setting/clearing increments the
dispatch revision, so refresh context before subsequent writes or completion.
An exact retry returns the original setting receipt; `get` returns current state.

Overdue attention does not interrupt, fail, or complete the worker. Completion
before the backend's overdue transaction suppresses the notice. Clearing or
resetting preserves previously recorded notices. Wait timeouts and Host
`progress_unconfirmed` remain separate observations and never authorize an
interrupt. Explicit urgent delivery correlated to a provider turn is not
provided by these deadline operations.
