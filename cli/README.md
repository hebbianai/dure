# Dure CLI

The executable [dure.mjs](dure.mjs) and its [command modules](lib/) own command
syntax and receipts. Read the installed version's help instead of maintaining
a second command catalog:

```sh
dure --help
dure client --help
dure read --help
dure runtime --help
dure runs --help
dure send --help
dure send-keys --help
dure computer --help
```

For this checkout, use `node cli/dure.mjs --help`. Runtime requirements and
packaged files are declared in [package.json](package.json). Install through
`pnpm dure:install` or the installed CLI's `install --global` flow; do not copy
an individual script out of the immutable bundle.

An installed version keeps its private Node runtime and internal executables in
`bin/`. Managed agent launches add only the version's `commands/` directory, which
holds `dure`, to `PATH`, so the user's own Node and package managers keep their
global prefix. When verification reports `immutable bundle digest does not match`,
the message names the entries that differ from the version's
`artifact-manifest.json` and how to restore the build.

Automatic stable-app startup refuses to replace a newer managed CLI package or
backend build with an older one. Open the current Dure app if it reports
`automatic Dure CLI downgrade refused`. Explicit CLI installation retains its
existing replacement behavior. Already shipped older apps may predate this guard.

A copy of the app retained under `~/Library/Application Support/Dure/App Backups`
refuses to start, and its bundled bootstrap refuses to publish shared files.
On startup the installed app renames idle `.app` copies there to
`<name>.app-backup`, so LaunchServices no longer launches them; a copy that still
runs processes keeps its name until they exit, and nothing is deleted.
`dure diagnostics` names the bundle behind the app, the current session, any
other live process trees and the shared hook scripts, and `dure computer`
permission failures name the copy macOS checks for the session.

Its `refusals` section counts the starts, account moves and restarts that a check
stopped on this computer in the last 30 days, by first reason, and whether the
next try got through. It reads the local backend's records without starting the
backend, sends nothing and never changes the exit status. `coverage: partial`
means that some refusals leave no record yet; `not_recorded` names them.

Read-only inspection, runtime mutation and connected-client presentation have
different effects. A delivery receipt does not prove provider acceptance or
task completion, and a timeout does not prove that an operation stopped. Inspect
the exact target and retain the operation's idempotency key after an uncertain
result; never replay an input batch blindly.

Headless managed Runs accept local text and semantic keys by their exact Session
and workspace IDs, without opening a pane or registering a client Agent:

```sh
dure send --workspace WORKSPACE --json SESSION "continue"
dure send-keys SESSION Down Enter --workspace WORKSPACE --json
```

Both resolve and fence the current live Host generation. A lookup that a busy
Host or a loaded machine cannot finish is tried up to three times; if it still
fails, nothing is written and the command can be retried. Inspect an interactive
prompt before selecting keys and read the Session afterward to verify its result.

Conversation recovery retains the original project and working folder. Recovery
commands reject `--project`, `--path` and `--cwd`. To move an idle or stopped
Claude or Codex conversation in Chat or Terminal mode, explicitly select a
project registered on its owning backend:

```sh
dure runs move AGENT --project DESTINATION --json
```

Review the returned source and destination paths, conversation identity, account
reference and source revision. Run the returned exact Apply command, which carries
`--move-plan` and requires `--confirm-restart`. Keep its status/retry commands after
response loss. The backend uses the runtime-transition journal, verifies the exact
history and source generation, resumes with the same conversation ID and an
explicit Codex working root, and commits the Agent workspace with the new runtime.
Original Run records remain launch provenance. Runtime inspection carries committed
move evidence so the shared pane projector and `runs open` can converge the exact
source generation to the destination. No project files are copied or
deleted. SSH requests run this operation on the selected backend; they do not move
history or credentials between hosts.

This first capability refuses live or unobservable sources, structured Chat,
Claude's project-scoped history, and retained checkout claims. Use the returned
reason to identify the unsupported boundary; do not relabel project metadata or
force-stop an active provider. When failed target startup reports `repair_required`,
the returned rollback command uses the existing revision-fenced runtime repair to
resume in the source folder. Its `runtime switch --expected-revision` retains the
source account unless an account change is explicitly requested. An uncertain
startup requires status inspection first.
Older backends refuse the new capability before effects. Desktop menu integration,
live idle transitions, retained-checkout handoff and Claude history relocation
remain separate acceptance work.

Moving a pane to another Space does not change its process's working directory.

`dure tui` lists managed agents across Spaces from a terminal, including over SSH
without the app, and attaches to the selected one. Press `Ctrl-\` then `d` to
detach and return to the list. `dure tui --all-backends` lists every configured
backend profile in one list with a BACKEND column and attaches through the
agent's own backend. See `dure tui --help`.

Agent-facing instructions are packaged in [the Dure skill](skills/dure/SKILL.md)
and the separate [orchestration integration](../orchestration/integration/SKILL.md).
The [lead skill](skills/dure-lead/SKILL.md) is the loop behind `dure run --lead`:
one agent splits a goal into issues, starts a worker Run per issue and reports.
Customer-facing guides belong to [public documentation](../docs/public/).

Browser input errors retain their machine-readable `error.code` and include
`message`, `hint`, and an `option` name when applicable. Unknown or duplicate
options, missing option values, and invalid wait states are rejected before
backend selection. Supplied values are omitted from these diagnostics.
Use `--value=--json` to enter a literal value that matches a supported option;
use `--` before literal positional values. Native `browser exec --command`
strings retain their own value grammar.

## TypeSafe Jev evaluation

`dure jev evaluate` submits explicit state and typed questions to
[TypeSafe's evaluation API](https://docs.typesafe.ai/api). It works without a
running Dure app. Set `TYPESAFE_API_KEY` in the invoking process's environment,
save this non-sensitive example as `request.json`, then run
`dure jev evaluate request.json --json` (or pipe JSON to `dure jev evaluate -`).

```json
{
  "state": "The app crashes whenever I open Settings.",
  "questions": {
    "bug": {
      "type": "noul",
      "instructions": "Does this report broken application behavior?"
    },
    "area": {
      "type": "choice",
      "instructions": "Which area should be investigated first?",
      "criteria": { "settings": "Opening or using Settings", "other": null }
    },
    "impact": {
      "type": "score",
      "instructions": "How severe is the reported impact?",
      "criteria": ["Cosmetic", "One feature is impaired", "App cannot be used"]
    }
  }
}
```

The optional `model` defaults to `jev-latest`; use a published version ID for
repeatable model selection. Questions share one state and are evaluated
independently. Results preserve question IDs, the responding model, answers,
probability distributions, confidence and token usage. Noul is a probability
from 0 to 1; Score is a position between zero-based rubric levels.

The existing Dure MCP integration exposes the same operation as `jev_evaluate`,
with the request object as its arguments. Set `TYPESAFE_API_KEY` in the MCP
server's environment; the Codex integration forwards that variable by name
without storing its value. After installing a CLI bundle containing this tool,
update the integration and restart the provider to refresh tool discovery.
The source-checkout CLI is `node cli/dure.mjs jev evaluate request.json --json`.

The command sends only supplied input from the machine running the CLI or MCP
server, directly to TypeSafe, which bills API usage. Remote use needs the key
on that host; `--backend` does not route this operation. Dure does not collect
repository files, change the active coding model, or act on returned judgments.
Requests are bounded to 512 KiB, responses to 2 MiB, and API calls to 15 seconds;
TypeSafe's separate token budget also applies. Failures are not automatically
retried. A timeout can still have consumed tokens. `--json` emits typed error
receipts on stdout with exit code 2; successful evaluations exit 0.

## Licensing

Copyright (C) 2026 Hebbian AI. The Dure CLI is licensed under the
[Apache License, Version 2.0 (Apache-2.0)](LICENSE).

When a message wakes a terminal agent without an inbox, its Host may hold the
message until the agent can take it. Follow the printed `dure wait` command
(`diagnostic.follow` in JSON), or use `--track` to wait for that answer in the
send itself. The receipt says what happened at send time. `firstPrompt.state`
says what is known now. `held` means wait, `written` means typed into the
terminal, and `let_go` means nothing was typed. Follow the instructions to
send it again if you still want it. `unknown` means nobody heard what happened.
Dure keeps no copy to resend. An older Host or backend may give no answer.
A timeout is no reason to send again. Check the same wait command later.
If you sent again after a loss, the original delivery record stays in place.
A later child turn or request for help takes priority in `dure wait --children`.
A worker can still complete its task with `dure workflow done`.

For an inbox, `dure send NAME --track --json "message"` returns a private
`receiptPath` for `dure wait --message PATH [--until observed|acknowledged|turn_started]`.
Every send starts terminal and chat input with a header the CLI builds:
`[dure send · from AGENT]` when it runs for an Agent (in its managed Session or a
Chat agent's tool shell, named as the app lists it or, when the app does not list
it, by its Run), or `[dure send · unregistered]` otherwise. A tracked message carries it as its
title. `--from NAME` adds a self-chosen ` · label NAME`, and a provider command
such as `/compact` (input whose first word is `/name`) is sent without the header, or refused where it would not run,
as in a terminal that takes a long one for pasted text: over 800 characters or 3 lines in
Claude Code, over 1,000 characters in Codex
(`dure send --help`). The header marks input an
agent or script sent; a missing header does not prove that a person typed the
text, so approvals for money, limits or credentials must come from the person in
the app.
An agent started with `dure run --send-delivery inbox` takes `dure send` only
through its durable inbox: every send to it becomes a tracked message, options
that only terminal input has and provider commands are refused for it, and
nothing falls back to terminal input. The Run records the choice
(`sendDelivery`), and nothing changes it later.
See `dure send --help` and `dure wait --help` for evidence limits. Native Codex
progress also appears in `dure inspect --json`, `dure ls`, and pane headers after
five quiet minutes of thinking. This is an observation, never an automatic stop.

### Restoring agents after a reboot

`dure resume --all` restores every agent whose Host is gone, each into its own
conversation, worktree and account, without an open app. Only a Host the
operating system proves is gone is replaced; running agents and Hosts that are
merely not answering are left alone. Run it again at any time: restored agents
then report as already running.

`--json` returns `restored`, `alreadyRunning`, `skipped` and `failed`, with a
stable `reason` and a `message` on each skipped or failed agent. Skipped agents
do not fail the command; a failed restore exits 2. `--dry-run` reports the plan
and changes nothing. `--include-exited` also restores agents whose provider had
already exited on its own. For one agent use `dure runs resume`.

### Scheduled operational tasks

Schedules use isolated Git worktrees by default. Use `dure schedule create
--no-worktree --project ID --cron "0 9 * * *" -- "review operational status"`
for a registered project folder, including a non-Git directory. Runs then share
that folder. The selected backend must advertise `schedule.worktree_project_root_v1`;
older backends refuse the opt-in before a schedule is changed. Git-specific
`--base-commit`, `--branch` and `--setup-command` options cannot accompany it.

An agent hibernates after one day of confirmed idle, or after 30 minutes if a schedule
started it. `dure runtime idle set` changes the day, and `dure runtime idle` counts the
rests and wakes of the last seven days. A person's agent stays awake while a command
still runs in its terminal, while account recovery is going to continue its failed turn,
or as a
Cursor terminal. A
hibernated agent keeps its conversation, and `dure runtime wake` resumes it. `dure ls` and
`dure runs list` show it as `resting`, and for how long. A `dure send` wakes a
hibernated terminal agent, and a hibernated chat-runtime agent it reaches through its
backend, as where no app runs. While the account of a hibernated terminal agent is at
its usage limit, `dure send` sends nothing and says until when. A message no program
waits on, such as a mention or a child's result, is kept and wakes the agent after
the reset. No message wakes an ended agent, or a hibernated Cursor
terminal. `dure runtime idle disable`
covers agents a person started, not scheduled ones; `dure runs keep-awake NAME on`
keeps one agent of either kind awake. Once a scheduled agent has
stopped, its `automation-*` worktree is removed only when it has no uncommitted or
untracked changes and every commit on it is already on the repository's default
branch; ignored files such as build output go with it. Otherwise the worktree is
kept. The branch always stays, and a wake restores a removed worktree at its path.
Both apply on the chat runtime too: a chat-runtime agent is idle once its
conversation has no running or queued turn and no open question.

A schedule saved in the app while Default agent pane is Terminal records
`interactionPreference: "native_cli"`, and its runs start as terminal sessions.
Recording it needs `schedule.interaction_preference_v1`; on an older backend the
app saves the schedule without it. `dure schedule set` keeps the recorded value.

`dure schedule create --agent AGENT --cron "M H D M W" <prompt>` sends the prompt
to an agent that exists instead of starting one. The prompt takes a turn of its
own: while the agent works, has a question or an approval open, or its last turn
stopped at a usage limit or its sign-in, the occurrence waits, and a later one of
the same schedule is merged into it. A prompt that still waits when its schedule
is turned off or deleted, or comes to send another prompt or to another agent, is
not sent. A hibernated agent wakes
for it, except a Cursor terminal, whose prompt waits until it runs
again. Once the agent was ended or removed, the schedule turns
itself off, and `dure schedule runs` says why.
It needs `schedule.agent_target_v1` on the backend.

Pause a schedule in place with `dure schedule set ID --disabled --expected-revision N`
and resume it with `--enabled`. The same command can change `--cron`, `--timezone`,
`--name`, `--prompt`, `--model` or `--effort`. It keeps the schedule's other fields,
its ID and its revision history, and the backend refuses a stale revision.

A schedule that starts agents pauses itself after three timed runs in a row without progress.
After 10 minutes, a run counts if it failed to start, reported no turn, or is waiting for
folder trust or an answer before its first turn, and a sign-in or usage limit still counts
even after a turn. If the provider doesn't report turns to Dure, a terminal run counts
only if it fails to start or waits for folder trust.
If you trust the folder after the pause, the waiting run starts, but the schedule stays off
until you run `dure schedule set ID --enabled --expected-revision N` with the revision from `show`.

A scheduled run whose provider doesn't trust its folder waits for the person's
answer in Dure while the app is open on the backend's computer. `dure schedule
runs` names the folder, and only the person can answer. Runs of the schedule that
come due meanwhile are recorded as skipped (`schedule_skipped_folder_question`) and
never start later. After Trust the waiting run starts. After Don't trust it ends with
`agent_spawn_folder_not_trusted` and the schedule is paused, as with
`dure schedule set --disabled`; enabling it asks again at the next due run. Where no app can ask, a Claude run needs an
existing trust decision in the selected account: for that folder, for its
repository's main folder or, outside any repository, for a parent. Without one it
fails with `schedule_claude_project_trust_required`; Dure does not accept trust
dialogs or turn bypass approvals into folder trust. While the app is open there,
Dure asks at the next run: use a new run-once key or wait for the next occurrence.

`dure schedule runs` and `inspect` distinguish launch acceptance, current provider
attention, and the retained completion report. Backends advertising
`schedule.runtime_observation_v1` provide bounded, read-only runtime observations
and exact session/workspace IDs. For a chat-runtime run, which has no session, a
current backend reports whether its turn is working, idle, waiting on a person or
failed; a sleeping or stopped agent is named as such. Older backends retain their
launch/report view.
Waiting or unavailable observation is not evidence of completion or exit;
inspect the session for startup prompts. Only the durable report marks completion.

`dure client project add PATH` returns the app registration plus `backendProject`:
the canonical backend project ID and schedule arguments, or an exact quoted
`dure projects register ... --path PATH --backend ID` command. A local folder uses
the local backend. An SSH folder uses the one backend profile that reaches that
app host, matched by the host, port and user the app registered (the fields
`dure profiles add` and `dure backend install` pin), from this machine. Failed
discovery is reported as unchecked. For an SSH folder that no profile reaches,
or several do (`reason` `ssh_host_backend_profiles_ambiguous`, with
`matchingProfileIds`), the guidance is executed on the owning SSH host, since
app host IDs are not backend profile IDs. Keep registration and schedule commands on the same backend;
app project IDs alone do not register backend projects.

`dure client host add ALIAS` (an SSH config alias) or `dure client host add --hostname
HOST --user USER [--port PORT] [--identity-file PATH]` adds an SSH host to the app, as
its SSH hosts screen does, and prints its `registration.host.id`: the `APP_SSH_HOST_ID`
below. It needs the app running on this machine, which keeps the host list. It
reads the key the server shows with a handshake that logs in to nothing, and
`registration.trust` says whether that key is trusted (`known`, `unknown`, `changed`
or `unchecked`), with its fingerprint and, for an unknown key, the person's one-time
command to check and accept it. An unknown key also waits on a card in the app,
where the person accepts or declines it; `trust.ask.state` says `waiting` or
`declined`. A changed key comes with no command and no card.
`dure client host key APP_SSH_HOST_ID` checks a registered host's key again.
`dure client host key APP_SSH_HOST_ID --wait [--timeout SECONDS]` waits for the
person's answer on that card instead, up to 600 seconds by default (0 reads it
once). It reads the card from the app and never connects to the server, so it can't
say what the server shows now. It exits 0 once Dure holds a key it accepted for
the host, 1 when the person declined it or the card closed without one, and 124
while the card still waits.
With `--fingerprint SHA256:...` either command trusts the server's key if it is
exactly that one and the host is new to Dure: nothing is on file for it, and
Dure has never checked, connected to or shown it on this computer, nor printed
that fingerprint. Hosts already registered when Dure first kept that record
count as checked. The key is kept in Dure's own known_hosts,
never in `~/.ssh`, and Dure's connections and backend profiles trust it only
while the person's known_hosts files hold no key for the host; pairing a phone
doesn't read it yet. `trust.given` says what became of the fingerprint; anything
but `accepted` or `alreadyTrusted` exits 1 and trusts nothing.

`dure client host ports APP_SSH_HOST_ID` lists the TCP ports the host user's own
processes listen on there, with each process name, and this computer's forwards
to them, as the host's Ports in the app do. `--forward PORT` forwards one of
those ports, never another user's, to a loopback port here: the same number when
it is free, otherwise another, which `forwarded.url` names. The app opens it
again at every launch until `--stop PORT`. A forward connects over the host's
SSH connection only when something connects to it here. When the ports can't be
read, the answer still lists the forwards without `listening`, says why in
`listError`, and exits 1 when nothing but the list was asked; a `--forward` or
`--stop` that worked exits 0.

To use a Dure backend already running on a registered SSH host from this machine,
run the printed `dure profiles add ID --host APP_SSH_HOST_ID`. It connects with the
keys the app trusts for that Host, looked up as the app's own connections look them
up: the SSH config alias's `HostKeyAlias`, the known_hosts files `ssh -G` names and
revoked keys. With none it stops before connecting and says what to do. It confirms the
backend answers, pins its identity and writes an owner-only SSH profile usable as
`--backend ID`. It installs nothing: with no backend on the host it reports that and
stops. Run it again to refresh the pin after that backend is upgraded. When the app's
connections to the Host follow its SSH config alias, so does the profile: each
connection, `dure attach` included, takes the alias's whole route from Hmux at that
moment, through its `ProxyJump` hosts or `ProxyCommand`. It logs in as the saved user,
with no other SSH config and only the pinned keys, and every jump host must already be
in your own known_hosts. The alias is kept in `backend-ssh-routes.json`
beside the profiles. A profile added earlier starts following it after
`dure profiles add` runs again with the same ID.

`dure profiles remove ID` takes an SSH profile out again: its entry, its references
and route, and the host keys it pinned under the Dure home. It needs no app, connects
to nothing, and never deletes the key file or a known_hosts file a profile names
elsewhere; this computer's own backend profile stays. It first records the removal in
`backend-profile-removals.d/`, so this computer's backend drops the profile's consent
to messages and every relay to or from it, even if it was down meanwhile: added again
under the same ID, the profile starts with none. While that record can't be read, no
consent holds; `dure profiles messages --reset` drops them all, forgets which agents
this computer introduced to each backend, and starts it again.
When the person stops trusting a key accepted in Dure, or removes or re-addresses its Host, the app takes that key
out of every profile pinned to it as well. Each such profile stops connecting until
`dure profiles add` runs again with the same ID and pins a key the app trusts, which
after a withdrawal only the person can accept again on the card. The app closes its
own connections to such a profile at once, and its subscriptions there end; a
terminal already attached through the profile (`dure attach`) stays open until it
closes. A `profiles add` or
`backend install` asks the app for the Host's keys again before each connection to
the Host and on each side of writing the profile's copy of them. Once they change it
connects no more, restores nothing on the Host and adds or refreshes no profile. A copy
that landed just as they changed is taken away again, so that profile pins no key until
it is added again. The app goes over the profiles' copies again after it stops trusting
a key, so a copy written on its earlier answer loses the key too.

On a Linux SSH host (x86_64 or ARM64, 64-bit userland, glibc 2.34 or later),
`dure backend install ID --host APP_SSH_HOST_ID` sets that backend up first. It
reads the host without changing it and refuses another system, musl or an older
glibc, a 32-bit userland, too little free space, or a newer installed release
(unless `--allow-downgrade`). It then installs this CLI's release there: the
release's Linux backend payload (the Dure CLI and its backend, without the desktop
app), checked against the release's recorded digest and Dure's
release signature, which this CLI reads and verifies itself. The host downloads the
payload into a folder only its user can read, with `curl`, over HTTPS alone, and
reports its size, SHA-256 and BLAKE2b-512 (`sha256sum`, `b2sum`, `od`); it unpacks
that file only once the CLI has checked them. A file that doesn't match stops the
install and changes nothing there. A host that can't get it from that address, or
lacks one of those programs, gets it over SSH from this computer, which then
downloads it. A host that can't keep the file or work out its digests stops the
install with the reason, and nothing is sent. When the connection ends during the
download, the host stops it and removes what it has; one that is lost without a
word ends when the host's SSH server notices, and until then the host answers a
new try that an install is running. The payload is
installed in the host user's home without root, and its
backend activated in the user's login shell, whose environment it keeps. If activation fails, or the backend then running is not that
build, the host's previous Dure commands are put back. Once the profile is pinned
it sets up the systemd user service `dure-backend`, which starts the backend when
the host boots. That needs lingering for the host user, which the install asks for
without root. On a host that ends a user's processes at logout (logind's
`KillUserProcesses`), the backend needs lingering to outlive the install's SSH
login, so there the install asks for it before the activation and, where the host
refuses it, installs nothing and names `sudo loginctl enable-linger $USER`. It
then lists what is not ready yet, from
`dure doctor` on the host; if the host will not start its backend at boot,
that is listed too (`start-at-boot` with `--json`), with the command to run there.
Setting up or stopping the service leaves a running backend and its agents alone,
and a service you disable stays disabled. Run the install again after an update to move the host to the
new release. The host downloads the Claude chat runtime (about 290 MiB) when its first
Claude chat starts, not at install; `dure doctor` there says so when its home has no
room for it. A host that already has one gets the new one during an update, and
`dure backend prepare` on the host does it by hand.

Add `--register-backend` to make a new repository usable by `dure run` and
`dure schedule` in the same command: when that backend (local, or the SSH profile
that reaches the folder's host) reports the folder as unregistered, the CLI runs
`projects.register` for it under the same path-derived ID the printed command
would use, and `backendProject.registration` reports `created` (or `existing`
when it already was). The flag is opt-in because it writes a durable backend
project, whereas the app registration alone never touches the backend. If the
registration was requested but could not be performed (no local backend, an SSH
project that no single profile reaches, or a backend refusal), `registration` is
`failed` with a `reason`, the manual command naming that backend is still
printed, and the exit code is 1 while the app registration stands.
