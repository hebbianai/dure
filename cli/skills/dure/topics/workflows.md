# Dure: workflows

## Delegated workflows are not orchestration Dispatches

```sh
dure workflow delegate --summary <text> (--file PATH | --stdin | --instructions <text>) \
  [--provider ID] [--idempotency-key KEY] [--json]
dure workflow done --task <id> --dispatch <id> --generation <n> [--result <text>] [--json]
dure workflow show --task <id> --dispatch <id> --generation <n> [--backend ID] [--json]
```

A delegated task goes through three steps:

1. The delegating Agent runs `delegate` from its own terminal. A new worker
   starts and receives the task. `delegate` prints the task ID, dispatch ID and
   generation.
2. The worker finishes with `done --result "<summary>"`. Its prompt already
   includes that exact command.
3. The delegating Agent receives the result with
   `dure wait --task … --dispatch … --generation … --json`, or reads it later
   with `show`.

`delegate` does the same thing as the app's Delegate task action. It works only
inside a managed local Agent Session that the app lists. The CLI reads the
Session from the `HMUX_*` variables, checks that it is live, and finds the Agent
for it in the app's Agent list. It refuses `--backend`. The worker starts in
that Agent's workspace with the same permission mode. `--provider` defaults to
the delegating Agent's provider. A worker cannot delegate its own task again.

Instructions come from a file, from stdin, or inline. They can be up to 16 KiB
after trimming; CRLF line endings become LF. The summary is one line of up to
512 bytes. The app does not open a pane for a worker started this way. Find it
in `dure ls`, or watch it with the printed `dure read <session> --workspace <id>`
line.

When the worker's provider doesn't trust the folder yet, Dure asks the person
first. `delegate` then succeeds, says that the worker waits for their answer and
names the folder (`waitingForFolderTrust` with `--json`). The worker starts once
they trust the folder, and the task ends as `start_failed` if they don't;
`dure wait --task …` covers both. There is no need to send the task again. If you
do, use the printed `--idempotency-key`, or a second worker starts.

For a held first prompt, check the printed `dure workflow show` or
`dure wait --task` command. The worker keeps its session. A confirmed loss
can appear under `promptDelivery.errorCode` while the task is active.
A second send lets that worker finish the task with `dure workflow done`.
If a turn ends without `dure workflow done`, `dure wait --task` reports
`wait_task_incomplete` and the task stays active.

After a timeout or a `workflow_delegate_start_uncertain` failure, run the same
command again with the printed `--idempotency-key`. With that key, the backend
returns the original task instead of starting another worker. Without it, a
second worker starts.

**Do not use `workflow done` to finish an orchestration Dispatch.** Despite the shared
task/dispatch/generation vocabulary it is a different construct on a different
protocol method: `workflow.delegate_once.complete`, not the `dispatch.complete`
behind `orchestration_dispatch_complete`. An orchestration Dispatch still ends
only through the MCP tool above.

`done` completes the delegate-once workflow assigned to **this** managed Hmux
worker Session: it reads the session's own `HMUX_SESSION_ID`,
`HMUX_WORKSPACE_ID`, `HMUX_RUNNER_PRINCIPAL`, `HMUX_RUNNER_INSTANCE`,
`HMUX_CHANNEL_EPOCH`, `HMUX_HOST_INSTANCE_ID` and `HMUX_TERMINAL_EPOCH`, then
verifies the live Session still matches that exact generation. So it only works
from inside the worker, it requires the managed local backend, and it rejects
`--backend`. `--result` records up to 16 KiB in the same canonical receipt.

`show` reads an existing receipt without inferring Session state — it takes
`--backend` and rejects `--result`, so it is the safe way to ask "did that
already complete?" from anywhere. Both exit 2 on failure, printing
`error.code: error.message` (or that pair as JSON with `--json`).

Whoever delegated the work waits with
`dure wait --task … --dispatch … --generation …`, using the values `delegate`
printed; `dure wait --help` has the rest.
