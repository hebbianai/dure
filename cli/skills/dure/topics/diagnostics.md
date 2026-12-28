# Dure: diagnostics

When `dure` or the app runtime appears stale, collect the bounded one-shot
receipt before restarting anything:

```sh
dure version
dure diagnostics --json
dure diagnostics --check --require app,hmux,path
```

`diagnostics` reports CLI path shadowing, app descriptor liveness,
frontend/backend compatibility, and Hmux capability without exposing bearer
tokens or terminal content. It does not poll in the background.
`cli.freshness` separately compares this CLI's package version with the verified
running app. `cli_older_than_app` means its commands and bundled guides may lag
even when frontend/backend compatibility is current. Use the verified
`cli.channelLauncher.path`, when available for the same channel, for subsequent
commands or obtain the current PATH from a new terminal in that app. Existing
agents can keep running. Inspect the new executable's `version`, `diagnostics`
and `skills get dure` before continuing; do not replay uncertain operations.
`diagnostics --check --require cli` requires a known current or newer CLI package.
The default requirements remain `app,hmux,path`; version freshness does not claim
wire compatibility or live Session health.
`app.webviewDiagnostics` retains bounded desktop warning/error evidence across
window closure and app restart. Each row has the native window label, severity,
source, known failure code, first/last timestamps and recurrence count. Unknown
content is `redacted`; messages, stacks and console arguments are never included.
Text output shows the last eight rows; `--json` includes up to 256 retained rows.
Older apps report `unavailable`. Capture is rate limited and abrupt crashes can
lose pending observations; absence of a row is not proof that no error occurred.
`app.paneRecoveryDiagnostics` keeps the same kind of evidence for an Agent
pane whose Resume or Refresh failed, including the automatic Resume after the
pane's session exited. Each row has the step that failed (`exact_resume`, the
managed create of the same conversation, or `lineage_wake`, the backend wake
of a closed or hibernated runtime), its failure code (a backend code such as
`session_checkout_store_busy`, or `unclassified`), the Agent ID, first/last
timestamps and recurrence count. Messages and paths are never included. Text
output shows the last eight rows; `--json` includes up to 64. Run
`dure runtime get AGENT_ID --json` for the backend's current view of that
runtime. A row records a failed attempt, not a stopped session.
`app.dictationDiagnostics` keeps the same kind of bounded evidence for desktop
dictation faults (`device_not_available`, `sound_timeout`, `xrun`, etc.), with
first/last timestamps and recurrence count. On macOS, survivable stream reports
such as `xrun` stay inside the microphone helper without changing its wire
format, while fatal stream, helper, open, model and engine faults are recorded.
Sound, transcript text, paths, and OS error messages are never included. Text
output shows the last eight rows; `--json` includes up to 64. Older apps report
`unavailable`.

Its `selectedChannel` remains available even when the app descriptor is absent.
The `recovery` object provides read-only checks and session-preserving steps.
Hmux executable compatibility is not live backend or session health: run
`dure backend health --json`, `dure runs ls --json`, and then
`dure inspect <session-id> --workspace <workspace-id> --json` for the affected
session, keeping the same executable, channel and backend selection.

`app_stale_descriptor` means this app endpoint could not be verified; it does
not prove that any session exited. If the selected app stopped, reopen that
channel (for development, `pnpm app:dev` in its owning checkout). Managed sessions
run independently; reopening the app reconnects presentation. Save unsent
drafts before closing an app that is still running. Do not stop Hosts, delete
state, or create replacement Runs to repair app reachability. Keep the original
message receipt/idempotency key and inspect delivery before any resend.

`app_listener_failed` means the app is still running, but its local API
listener stopped accepting connections and the app gave up restarting it after
repeated failures. `app.localApi.lastFailure` gives the reason and the app's
open descriptor and thread counts at that moment. Save unsent drafts, then quit
and reopen that app channel. As with a stale descriptor, sessions keep running,
and Hosts and state must not be touched. A running app reports earlier restarts
in `app.localApi`.

`--check` is the opt-in automation contract: it grafts one `check` object onto
the same receipt — read `.check.required`, `.check.failed` and `.check.passed`,
not the top level — then exits non-zero when a selected runtime requirement is
not current. Without `--check`, degraded diagnostics still exit zero.
