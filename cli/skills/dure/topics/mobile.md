# Dure: mobile

The phone simulator is a pane of the app on this computer.
`dure client pane state PANE --json` lists its actions with their parameters,
and `dure client pane act` runs one (`dure client pane --help`).

```sh
dure client pane open mobile --space-id SPACE --json
dure client pane state PANE --json
dure client pane act PANE mobile.devices --json
dure client pane act PANE mobile.select --args-json '{"platform":"ios","deviceId":"EXACT_ID"}' --json
```

Discover parameters with `pane state`. Use `mobile.profile.save` then
`mobile.run`, and `mobile.preview` with mode `live` for iOS input. Poll
`mobile.status` for `busy: false`, errors and `preview.liveFrameReady` before
input; `pending` is not completion. `mobile.boot` and `mobile.install` also return
`pending` immediately and use the same operation status.

Give each new status observation a fresh idempotency key; reusing a key replays
the original observation. After an uncertain mutation response, retain its key.
Only an explicit `error.execution: "not_started"` refusal confirms that the
handler did not run. For `pane_not_found`, reopen the existing pane, confirm its
identity and actions with `pane state`, then retry with a new key. The original
key retains its refusal. Do not change keys for pending or uncertain operations.

`mobile.key` sends `enter`, `tab` or `escape` to the exact selected Android
device through the same operation owner; iOS is currently unsupported. Enter
submits a focused field when its app/IME handles that key. Protected screenshots
remain protected.

If a mobile pane is hidden, use `dure client space show <exact-space-id>` or
`app_space_show` with its observed `spaceId`, then enable `mobile.preview` and
wait for `liveFrameReady` before iOS input. Discover identities with
`dure client observe` / `app_observe`; do not guess a Space number. Showing the
Space reuses its pane and selected device without restarting either, and does
not bring the Dure window to the OS foreground.

`mobile.tap`, `mobile.swipe`, `mobile.type` and the other named actions accept plain arguments
without nested action JSON. Observe the screenshot before targeting guest dialogs.
Touch uses normalized coordinates (0..1) plus the width/height returned by
`mobile.capture`; a capture from the previous orientation cannot authorize input.
For iOS, `mobile.rotate` also sets the pane's viewing angle, retained across
preview reconnects. External Simulator.app rotations do not change this view;
set portrait/landscape through the pane before continuing its workflow.
Every device operation requires the exact platform/device ID. Android uses
`auto` preview. For evidence, `mobile.report.prepare` returns a reviewable text,
screenshot path and report ID; `mobile.report.agents` lists recipients.
`mobile.report.draft` requires that report ID and an explicitly authorized
recipient, accepts edited/redacted text, and never submits the draft.
