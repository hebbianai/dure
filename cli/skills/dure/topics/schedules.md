# Dure: schedules

## Schedule durable runs

```sh
# The selected detached backend owns the Schedule and every Occurrence.
dure schedule create --cron "0 9 * * 1-5" --timezone Asia/Seoul \
  --project project-id --provider codex -- "triage ready work"

dure schedule list --backend devbox --json
dure schedule show <schedule-id> --backend devbox --json
dure schedule runs [schedule-id] --backend devbox --json
dure schedule set <schedule-id> --disabled --expected-revision <revision> \
  --idempotency-key <stable-key> --backend devbox --json
dure schedule delete <schedule-id> --expected-revision <revision> \
  --idempotency-key <stable-key> --backend devbox --json
dure schedule prune <schedule-id> --backend devbox [--yes] [--json]
```

To pause a schedule, use `schedule set --disabled`, and resume it with
`--enabled`; do not delete and recreate it. `set` can also change `--cron`,
`--timezone`, `--name`, `--prompt`, `--model` and `--effort`. Every other field
is kept, and the schedule keeps its ID and revision history. Read the revision
from `schedule show`. The backend refuses a stale revision.

A schedule that starts agents pauses itself after three timed runs in a row without progress.
After 10 minutes, a run counts if it failed to start, reported no turn, or is waiting for
folder trust or an answer before its first turn, and a sign-in or usage limit still counts
even after a turn. If the provider doesn't report turns to Dure, a terminal run counts
only if it fails to start or waits for folder trust.
If you trust the folder after the pause, the waiting run starts, but the schedule stays off
until you run `dure schedule set ID --enabled --expected-revision N` with the revision from `show`.

With no `--project` or `--path`, the backend resolves the current directory.
Schedules use an isolated Git worktree by default. For operational tasks, pass
`--no-worktree` to run in the registered project root, including a non-Git folder:

```sh
dure projects register operations --path /workspace/operations --backend local
dure schedule create --project operations --backend local --no-worktree \
  --cron "0 9 * * *" --timezone UTC -- "review operational status"
```

A schedule can send its prompt to an agent that exists instead of starting a
new one each time:

```sh
dure schedule create --agent <agent> --cron "0 * * * *" -- "report where the work stands"
```

`--agent` takes an agent's ID or name as other commands do, and the schedule
keeps the whole ID. The prompt takes a turn of its own and is never sent on top
of a running one. While the agent works, has a question or an approval open, or
its last turn stopped at a usage limit or its sign-in, the occurrence waits, and a
later occurrence of the same schedule is merged into the one that waits. A prompt
that still waits when its schedule is turned off or deleted, or comes to send
another prompt or to another agent, is not sent; one asked for with
`dure schedule run` is sent though the schedule is off. A prompt counts as sent
once the agent's conversation or terminal has it: a turn its provider refused
shows in the conversation.
A hibernated agent wakes for it, except a Cursor terminal, whose
prompt waits until it runs again (`dure runs resume --confirm-restart`). Once the agent was ended
(`dure stop --keep`) or removed, the schedule turns itself off: a schedule never
starts an ended agent. `dure schedule runs` shows where each prompt stands, and
why one was not sent.
Such a schedule takes none of the options that describe a new agent
(`--project`, `--path`, `--provider`, `--model`, `--effort`, `--no-worktree`),
and `set` changes its `--cron`, `--timezone`, `--name` and `--prompt`. It needs
`schedule.agent_target_v1` on the selected backend; an older backend is refused
before anything is saved.

An agent hibernates after one day of confirmed idle, or after 30 minutes if a
schedule started it (`dure runtime idle` shows the setting and counts the rests and
wakes of the last seven days; `dure runtime idle set` changes the day). A person's
agent stays awake while a command still runs in its terminal, while account recovery
is going to continue its failed turn, or as a Cursor terminal. A hibernated agent
keeps its conversation for `dure runtime wake`. `dure ls` and `dure runs list`
show it as `resting`, and for how long; in `--json`, `resting.sinceMs` on a
`dure ls` row, and `liveness: "resting"` with `restingSinceMs` on a Run, which
read `exited` before. The `state` of a candidate in an ambiguous-name refusal
reads `resting` too, where it read `dormant`. A `dure send` wakes a hibernated
terminal agent, and a hibernated chat-runtime agent it reaches through its backend,
as where no app runs. While the account of a hibernated terminal agent is at its
usage limit, `dure send` sends nothing and says until when; a mention or a child's
result is kept and wakes the agent after the reset. No message wakes an ended agent,
or a hibernated Cursor terminal. Input queued in a hibernated chat-runtime agent's conversation,
such as a `dure send` through the app, wakes it where it stopped on a current
backend, and the input starts there. `dure runs resume --confirm-restart` wakes a
hibernated agent of either runtime. `dure runtime idle disable` does
not cover scheduled agents. `dure runs keep-awake NAME on` keeps one agent, scheduled
or not, awake however long it is idle; use it for an agent whose own program has to
keep running, and set it `off` when that is over. Once a scheduled agent has stopped, its `automation-*`
worktree is removed only when it has no uncommitted or untracked changes and every
commit on it is on the default branch; ignored files go with it. Otherwise it is
kept. The branch always stays, and a wake restores a removed worktree at its path.

A schedule occurrence starts on the provider's chat runtime when the provider
has one on the backend's host, like a new agent under the app's Chat default;
otherwise it is a terminal session. A
chat-runtime occurrence has no terminal Session: `dure schedule runs` names the
`dure runs show <operation-id>` command, and `dure transcript <agent-id>` reads
it, and `dure schedule runs` shows whether its turn is working, idle, waiting on
a person or failed. Idle hibernation and worktree removal apply to both
runtimes; a chat-runtime agent is idle once its conversation has no running or
queued turn and no open question. A schedule saved in the app while Default
agent pane is Terminal records that choice, and its runs start as terminal
sessions.
A start that fails after planning names the failed stage's code and its
`dure runs show` command, which names the stage too. A provider that is not signed in on that host shows
`Start blocked`: sign in there with the provider's CLI, then run it again.

Project-root runs share files; they provide no per-run Git isolation. Do not
combine `--no-worktree` with `--base-commit`, `--branch` or `--setup-command`.
This opt-in requires `schedule.worktree_project_root_v1` on the selected backend;
an older backend is refused before mutation. Existing schedules with no worktree
field retain isolated mode. Use the same backend for registration and schedules.

A scheduled run whose provider doesn't trust its folder waits for the person's
answer in Dure while the app is open there; `dure schedule runs` names the folder.
Runs that come due meanwhile are recorded as skipped, and Don't trust pauses the
schedule. Only the person can answer: never try to, and never enable a schedule
that they paused so.
Where no app can ask, a Claude run without a trust decision in its account fails
with `schedule_claude_project_trust_required`; choosing “Don't ask” does not grant
folder trust. Never answer a trust or other startup prompt yourself. While the
app is open there, Dure asks at the next run: use a new run-once key or wait for
the next scheduled occurrence.

`schedule prune` previews agents from timed runs stuck at a question, sign-in
or usage limit and finished Chat runs, even after you delete the schedule.
It leaves agents alone if they are working, have been written to since launch,
manage others, were started by hand or have unsaved work.

Check the terminal warnings because the Host cannot detect all typing.
`--yes` reads again and removes only agents unused then, keeping workspaces as
`dure remove` does. Exit 0 means no removal failed. Disable the schedule first
if it should launch no more. Older backends with `schedule.runtime_observation_v1`
but no `schedule.cleanup_v1` handle only stuck runs, without these protections.

`schedule runs` and `schedule inspect` include current runtime attention and exact
session/workspace IDs when the backend supports `schedule.runtime_observation_v1`.
Input/approval attention calls for inspection; waiting can include a startup
dialog. Unavailable observation proves neither exit nor task completion. Old
backends keep the launch/report view. `launchState: started` is launch acceptance;
only the retained Dispatch completion report proves the task reported completion.

Schedules survive app and client disconnects; they invoke the same durable
Run saga as `dure run` and never require a WebView timer. Reuse mutation
idempotency keys after uncertain responses and use the exact observed revision
for deletion. The retired `auto` command and automation JSON files are not
an authority or fallback.
