# Dure: recover

## Find and recover an existing Run

`dure ls` observes Sessions. `dure runs list --json` reads durable Run records,
including headless Runs after an app restart. Follow `nextCursor` with `--cursor`
until null, keeping the same backend. `launchState` records the original launch;
it does not prove that a process is still running. For a Run that did not launch,
`dure runs show` names the stage and the error (`launch` in `--json`). For one
that has a runtime, `Last started` says when it was started and by what: a
request from the app, a phone or the CLI, account recovery, a message that
waited for it, a schedule, or Dure itself, after an update or because the process
had stopped (`runtime.projectionContext.lastStart` in `--json`). An agent that
last started before its backend kept this has no such line, nor does one whose
start can't be told for sure: a terminal restarted through its host
(`dure hmux rehost`), a Chat started again with Resume, or a start that was tried
again or waited for an answer about its folder. A deadline starts nothing.

`Model` in `dure runs show` and the `MODEL` column of `dure ls` say which model
and effort an agent's latest turn ran on, as Claude or Codex recorded them. An
agent started without `--model` runs its account's default, so read it here
rather than guess. Where that is not the model the agent is set to, `show` warns
and the column adds `(set to MODEL)`; `--json` says it as `differs`, in
`turnModel` and `turnModels`.

```sh
dure runs show worker --json
dure runs open worker --space desk-id --json
dure runs resume worker --json                 # preview only
dure runs resume worker --confirm-restart --json
```

After a reboot, `dure resume --all --json` restores every agent whose Host is
proven gone and lists the rest with reasons; add `--dry-run` to preview. It never
replaces a running or unresponsive Host. A restored Claude terminal agent whose
own records name a cron job or a pending wakeup gets one first prompt: when its
last record is from, the cron jobs to check, the wakeup to set again, and that a
script it started in the background may still run. Any other restored agent gets
no prompt.

A name selects an Agent in the app's list before earlier Runs of that name. Use
`project/name`, or the exact Agent or operation ID, when names are ambiguous. `open` places the
current existing runtime without launching another provider. `resume` preserves
the conversation: a confirmed stopped source with a waiting deferred target uses
backend wake; an existing native source uses the local recovery broker. A Chat
Agent whose provider process ended relaunches on the same conversation through
the backend's recover; a running one is left as it is, so the restart is safe to
repeat. An Agent whose runtime change, such as an account switch, did not start
its provider (`repair_required` in `dure runtime get`) restarts as it was before
that change, with the same account and conversation, through the app's repair.
All work without an open app and publish the new binding. A resume that started
Claude also says when Claude waits for a person before it works: `startWait.on` is
`login`, `code_mode`, `approval` or `terminal` (something else in its terminal). The
resume succeeded, so don't repeat it: show the person that terminal. A retained
Run record alone does not prove reboot recovery is possible. A `retry_required` or `failed` launch whose
Agent never got a runtime does not make its name ambiguous.

When you have only a provider conversation ID, continue the conversation from that:

```sh
dure runs resume --conversation ID --provider claude --json                     # preview
dure runs resume --conversation ID --provider claude --account ACCOUNT --json   # on another account
```

The preview says which of two things its Apply does. When an Agent has the
conversation and its session has ended, the same Agent gets a new session and
keeps its name, folder, manager, children, inbox and goal. A session that still
runs is refused and left running. When no Agent has it, for example after the
Agent was removed, a new one starts. Run the returned Apply command: it names
what the preview found and is refused if that changed. `--new-agent` starts
another Agent although one has the conversation; its receipt then prints the
`dure stop AGENT --keep` that ends the earlier one (`continuation.stopEarlier` in
`--json`), where Hmux on this computer confirms that it still has the
conversation, or it has no terminal session, as a Chat Agent. Nothing ends it by itself. Several Agents on one
conversation are refused and listed. So is an Agent of the same folder that
ended without anyone recording its conversation, because it may be this one.
Each comes with the command that continues exactly that Agent.

**To change an Agent's account, use `dure runs switch-account`, also for a lead,
and don't stop the Agent first.** `dure remove` removes it, and a new Agent on its
conversation has none of its children or Messages.

A new Agent runs as a terminal session in the project's root folder, selected
with `--project PROJECT` or `--path`, or with
`--worktree PATH` in the project's existing Git worktree rooted at PATH. That
folder must be where the conversation started; `dure runs resume <agent-id>`
names it for a removed Agent. A Claude conversation that started in a subfolder
of the same checkout resumes in that subfolder while it exists, and any other
one in that root folder. Pass `--account` for the account that owns it. The
Apply command also retries after an uncertain response. A
conversation another session still holds is refused and that session keeps
running. A running local app lists the new Agent, as it does a `dure run`, and an
earlier Agent's pane on the same conversation points to it; `dure runs open`
places its pane.

Resume, Refresh and runtime/account switching keep the Agent's original project
and working folder. Recovery still rejects `--project`, `--path` and `--cwd`.
Use `dure runs move AGENT --project PROJECT --json` to preview moving an
idle or stopped Claude or Codex conversation on its owning backend. Review the
exact source, destination, conversation and credential reference, then use the returned Apply
command with its `--move-plan` and `--confirm-restart`. Retain the exact plan and
backend for retries. The shared runtime journal owns the workspace handoff; project
files and original launch provenance are preserved. It does not migrate hosts.
An apply refused before anything stopped because the source was busy, kept or
changed since the preview reports `state: "refused"` and returns only
`continuation.preview`: that plan is spent, so preview again.
When an apply's refusal doesn't say whether the move began, as for a login
that can't be used, the CLI reads the Agent's runtime once: `state: "refused"`
with the same `continuation.apply` means nothing changed, and `state: "waiting"`
means the move is under way and finishes on its own. Only `state: "unconfirmed"`
leaves it open; then keep the exact plan.

A live source requires a preview of its exact idle revision and output position.
Any activity after preview refuses the move; preview again only after the source
is retained and idle. The Agent keeps its original checkout claim across the move,
including reconnects and rollback. No worktree is deleted or copied.

Claude Terminal moves require CLI 2.1.223 or later: its documented exact
`--resume UUID` lookup searches all project directories. Dure checks the installed version and selected
account's history before stopping; missing or ambiguous transcripts are refused.
It neither copies that history nor forks a new conversation. See the
[Claude CLI reference](https://code.claude.com/docs/en/cli-reference#cli-flags).

From CLI 2.1.285, `--resume` can open a background session that still runs, in its
original folder, and stopping the terminal doesn't stop that session. So on macOS and Linux
Dure first checks that none runs this conversation, before the stop and again before the start:
in `claude agents --json --all`, the process table and Claude Code's own record of its workers.
If one does, the move is refused with `agent_project_move_background_session`: stop it with
the `claude stop <id>` command the refusal gives, from another shell on the agent's computer, then
preview again. What is typed in the agent's own terminal while Claude Code shows its agents counts as
unsent input, which also holds the move back. Dure never stops the session itself. The list and
the record are read for the account the agent uses now and for those Dure switched the
conversation away from, as `claude stop` finds a session only on its own account: the command
names that account's folder, or none for Claude Code's default one. When Claude Code can't be checked, for example with its agent view turned off, the move is refused
too, and Chat is the way. On Windows these versions can't move a Terminal conversation yet: switch the Agent to Chat
with `dure runtime switch <agent-id> chat` or in the app, then move it.

The desktop Agent toolbar's Move conversation action uses this same preview and
restart confirmation, followed by the backend's committed workspace projection.
An uncertain response retains the plan; Check status can confirm completion or
show the source-folder repair action. Reopening a pane recovers an unfinished
plan from the backend journal; a backend restart refreshes read authority for that
same owner and operation. Chat keeps its existing conversation binding, so drafts
and attachments remain in the same composer. Pending terminal input is preserved.

Chat and Terminal moves preserve their mode. Unobservable sources remain
unsupported. Do not force-stop working Agents or edit project metadata to simulate a move. A failed target with `repair_required`
can use the returned rollback command to resume in its source folder through the
same journal. Inspect status first after any uncertain response. Pane placement
in another Space remains independent of the provider's working directory.

Keep both `--expected-revision` and `--expected-operation-id` in the returned
repair command. They bind repair to the exact failed move even if another client
creates a failed successor without advancing the source revision. Reuse its
idempotency key after response loss. If an older backend refuses the operation
fence, update that backend instead of removing the flag.

Keep the returned status/retry commands if a response is uncertain. Inspect first,
then retry the exact request instead of repeating a name-based resume. Wake must
retain its operation ID, journal revision and idempotency key; no separate publish
is needed. Native rehost returns a separate publish command. If it exits 75
because Hmux is still applying the rehost, or its publication was lost, run the
returned `continuation.finish` (`dure hmux rehost finish ...`): it waits on that
exact operation and publishes it once, never starts another, and is safe to
repeat until it exits 0. Exit 75 with state `waiting` has no finish: the backend
keeps trying the restart or switch by itself, so check its status command and do
not send it again. Resuming an Agent whose source Hmux already holds a
restart for continues that operation. Then use `open` to place the recovered
Run. On an SSH backend, wake, restart and Chat recover run from the client; a
native rehost runs on the backend's host.
For headless input/output, use the Session/workspace pair from `show` with
`read`, local `send`, and `send-keys`; an Agent name requires client registration, except
that `send` also finds it in the backend's Run records. Direct Session
input verifies the current Host generation without requiring an app registry.
It does not support `--backend`, `--window-label`, or broker idempotency keys.
For a lookup failure, check the selected channel with `dure diagnostics --json`.

For an interactive terminal prompt in a headless Run, send semantic keys using
the exact IDs, without first opening a pane:

```sh
dure send-keys SESSION Down Enter --workspace WORKSPACE --json
```

Inspect the prompt before choosing keys. The receipt proves PTY delivery, not
that the provider accepted a choice; read the Session again to verify it.
