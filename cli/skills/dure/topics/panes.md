# Dure: panes

## Connected-client Space and pane control

Create a Space in the background through the connected app:

```sh
dure client space create --name "Review" --json
dure client space create --json
dure client space create --name "Review" --select --json
dure client space show <space-id> --json
```

Omitting `--name` uses the app's next default name. Creation returns
`space.spaceId` without changing the selected Space. Pass `--select` to select
and mount it. Use that ID for `space show` or
`pane create --space-id`. The MCP equivalent is `app_space_create` with an
optional `name`; it retains its existing create-and-select behavior. Older CLI
clients also retain selection. Background creation requires an app advertising
`space.create_background_v1`; a newer CLI refuses an older app before creating.
If the response is uncertain, inspect `client observe` /
`app_observe` before creating again.

Pane placement belongs to a connected Dure client, not to Hmux or the detached
control plane. Use the explicit client surface when a script needs the same
split or close transaction as the app:

```sh
dure client pane split <reference-session-id> \
  --reference-panel-id <pane-id> --direction right
dure client pane move <pane-id> --from-space-id <source-space-id> --space-id <target-space-id>
dure client pane close <pane-id> --space-id <space-id> --yes
dure client workspace open <pane-id> --space-id <space-id> --target cursor
dure client project add /repo --space <space-id-or-name>
```

To tidy a Space, `dure spaces show <space-id>` lists every saved pane with its
session's `LIVE` state (`alive`, `exited`, `unknown`) and `IDLE` time, without
opening anything. `client pane state` and `pane act` open the Space of a pane no
window has opened yet, and `pane create` opens the Space it names; none of them
brings it to the front. Status `detached` is a pane that shows no terminal
now: it is too small and shows a status card, it is hidden behind another tab or
window, its Space is not on screen, or its large window has the terminal. That
says nothing about the session (`dure ls` does), and the actions the pane lists
need no terminal. `terminal.input` is one of them: without a terminal it takes
one line at a time and goes through the session's Host. A Space behind another
view lets go of its terminals after a while; `pane state`, and `pane act` with
an action the pane doesn't list, bring back the terminal of the pane they name.
`diagnostics.connection` (`--json`) has the connection's last `state`, `reason`
and `updatedAtMs`, or null when nothing reported one. Close a pane whose session
exited with `client pane close`, or every such pane in the Space at once:

```sh
dure client pane close --space-id <space-id> --exited        # lists them, closes nothing
dure client pane close --space-id <space-id> --exited --yes  # closes the listed panes
```

`--exited` selects only panes whose session `spaces show` reports `exited`;
`stale` and `unknown` sessions may still be running and are never selected.
Each close names the session it selected, so a pane rebound since the listing
is refused with `pane_changed`. Sessions and their history are untouched.
Closing requires an app advertising `pane.close_expected_binding_v1`; the
listing works with any app. Exit code 1 means some listed panes were not closed.

Open a local report or document with the same file viewer as the GUI:

```sh
dure client pane open file ./report.html --json
dure client pane open file ./report.md --space-id SPACE --json
dure client pane open file "/path/to/chart.png" --space Review --json
```

To show the person a page, report, chart or image you produced, write it to a
local file and open it this way. It renders inside Dure next to your pane and
needs no sign-in, so it works whichever account the person's browser uses. A
hosted link can open only for the account that published it.

Without `--space` or `--space-id`, the file opens in the Space of the pane that
runs the command. Outside a Dure pane, or when that pane is open in several
Spaces, use `client observe` to find the exact Space ID or a unique name.
Opening selects that Space in its owning window without OS foreground focus.
Relative paths resolve against the CLI's working directory; run this on the
connected app host. This operation does not use `DURE_BACKEND_PROFILE`, copy
remote files, or accept `--host`, `--backend` or URLs (including `file://`). An
SSH file remains an SSH file in the GUI; an identical local path does not reuse
its pane.

Markdown and HTML open rendered, and the pane's toolbar switches them to their
editable source. An HTML preview does not run scripts, submit forms or follow
links to other pages: `#section` links scroll the page, and other links show
their destination on hover. When the page has scripts, the preview says so and,
for local files, offers to open the page in the default app. Put everything a
page needs (styles, tables, inline SVG charts) in the one file; only `<img>`
references beside it are read from disk.
`design/mockups/<cluster>/<Name>/<state>.html` opens the mockup preview with the
app's design tokens. Browser's URL restrictions still apply.
The GUI opener reuses or restores the document pane and preserves its draft.
A reused pane without unsaved edits reloads the file, so after you change a
page, open it again to show the new version.
The receipt's `pane.panelId`, `pane.spaceId`, `pane.file` and `mounted: true`
confirm placement, not successful file loading. Missing/unreadable files show
the same error or candidate picker as a GUI open. After an uncertain response,
inspect `client observe`; reopening the same path in the same Space reuses it.
An older app without `file_pane.open_v1` is refused before mutation.

When the person needs to look at something now — a screenshot, a screen
recording, a PDF, a rendered report or document — present it instead of only
printing its path:

```sh
dure client pane open file ./screenshot.png --window --json
dure client pane open file "/path/to/demo recording.mp4" --window --json
```

`--window` puts the file in Dure's one presentation window: a large window,
raised and focused in front of the person, showing the same file viewer as a
pane (video plays with controls). It takes no Space. Presenting again replaces
the file in the same window, presenting the same file again reloads it unless
it has unsaved edits, and a closed window reopens. The header names the Agent
whose session presented the file. Agents without a shell use the MCP tool
`app_file_present` with the same `path`. The receipt's `window.label`,
`window.file` and `window.reused` confirm the window and the file it shows, not
successful loading. The path rules match `pane open file`: local to the
connected app host, no URLs, `--host` or `--backend`. An older app without
`file_window.present_v1` is refused before mutation.

Both forms need a Dure app on your own computer. An agent on a server usually
has none, and the command answers `client_unavailable`. Link the file in your
answer instead, with its absolute path as the text as well:

```md
[/srv/out/report.csv](/srv/out/report.csv)
```

In a Space, the person clicks the link in Chat, or the path in a terminal with
Cmd (Ctrl on Windows and Linux), and the file opens in the app's file viewer,
read from your computer. The text keeps the path readable where a link can't
open, such as on the phone. Add `:12` to open a line. A path with spaces opens
from Chat only and goes in angle brackets: `[/srv/a b.csv](</srv/a b.csv>)`. On
Windows, write it with forward slashes, as in `C:/out/report.csv`: Markdown
drops some backslashes.

Mobile simulator workflows use the same pane UI and native device owner:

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

`project add` registers a shared working location in the connected app and
creates no pane, session or worktree; it is the client-side counterpart of the
backend-only `dure projects register` (`dure projects register --help`). In a local project added only from
the command line, Codex ignores the repository's own `.codex` settings until
someone adds the folder in the app (**Open local folder**), even though it is
listed already. A local folder uses the local
backend; an SSH folder uses the one backend profile that reaches its app host
(same host, port and user). Its `backendProject` receipt reports the canonical backend
project ID and schedule arguments when registered. Otherwise it prints a quoted
`projects register ... --backend ID` command, or, with `--register-backend`, runs
that registration itself so `dure run --path` works right away;
`backendProject.registration` then reads `created`, `existing`, `not_requested`
or `failed` (exit 1, reason included, manual command kept). The flag is opt-in
because it writes a durable backend project.
An unavailable/older backend is reported as unchecked, not unregistered. For an
SSH app project that no single profile reaches, run the printed command on its owning
host, or run the printed `dure profiles add ID --host APP_SSH_HOST_ID` to use a
Dure backend already running there as `--backend ID`; it installs nothing and
stops if none answers. It connects with the keys the app trusts for that Host, found
as the app's own connections find them. On a Linux host,
`dure backend install ID --host APP_SSH_HOST_ID` installs this CLI's release
there first, then pins the same profile and lists what the host still misses. It also
starts the backend when the host boots, or says what to run there for that. A Host
behind a jump host needs every hop trusted once with `ssh <hop>` before **Set up…** or
`backend install` works. An app host ID is not a backend profile ID. The app project ID is never a schedule project selector.
`split` creates the pane through the app's existing correlated transaction.

`pane move` uses the same transaction as the pane menu’s **Move to Space** and
Space drag. It preserves the pane ID, running session and selected Space. The
source pane is removed and one destination pane remains. Repeating the same
source/pane/destination is a no-op; inspect `client observe` after an uncertain
response before requesting a different move. It requires `pane.move_v1`.
`close` requires the exact Space and pane identity plus explicit confirmation;
it never selects a pane by focus or display name. `workspace open` resolves that
same exact pane generation and opens its local project or Agent worktree through
the app's native target catalog. It never falls back to a base repository or a
different editor. Omit `--target` only after a target has completed successfully
and become the client preference. All commands return typed JSON with `--json`.
If no Dure client is connected, they fail with `client_unavailable` without
treating `agents.json` as an authority.

Inspect `dure client pane state <panel-id> --json` for available actions. If it
offers `refresh`, `dure client pane act <panel-id> refresh --json` invokes the
same conversation recovery as the UI Refresh and Resume session controls,
including recovery after a source checkout has closed. For recovery without an
open app, use `dure runs resume` (`dure skills get dure recover`).
