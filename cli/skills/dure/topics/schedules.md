# Dure: schedules

A schedule belongs to a backend, which keeps it and starts its runs with the
app closed too; a run in a terminal, and the question about a folder, need
the app open on that computer. `dure schedule --help` has the commands and
options, when a schedule pauses itself, and what `--agent`, `--no-worktree`
and `prune` do; `dure runtime --help` has when an idle agent rests.

## Start an agent at set times

```sh
dure schedule create --cron "0 9 * * 1-5" --timezone Asia/Seoul \
  --project project-id --provider codex -- "triage ready work"
dure schedule list
dure schedule runs [SCHEDULE_ID]     # where each run stands
```

Each run starts a new agent in a worktree of its own. `--no-worktree` runs in
the project's folder instead, for work that is not on code: such runs share
its files.

## Send a prompt to an agent that exists

```sh
dure schedule create --agent AGENT --cron "0 * * * *" -- "report where the work stands"
```

The prompt takes a turn of its own. While the agent works, has a question
open or stopped at a limit it waits, and a later one is merged into it.
`dure schedule runs` shows where each prompt stands: `Sent` means the agent
has it, not that it answered, and one that waits or was not sent says why
where Dure can read it, with the command where one helps. Once the agent was
ended or removed, the schedule turns itself off.

## Pause, change, try

```sh
dure schedule show ID                                     # prints its revision
dure schedule set ID --disabled --expected-revision N     # pause; --enabled resumes
dure schedule set ID --cron "0 8 * * *" --expected-revision N
dure schedule run-once ID --expected-revision N           # one run now, also while it is off
```

Each change makes a new revision, which the command prints; an older one is
refused. Pause with `set --disabled` rather than deleting and creating again:
the schedule keeps its ID and its history. After an unclear answer, repeat
the command with the `--idempotency-key` it printed as `Retry key`.

## When a run doesn't do its work

- **Its provider doesn't trust the folder**: Dure asks the person, and runs
  that come due meanwhile are skipped. Never answer a trust or other startup
  prompt yourself, and leave off a schedule whose run reads `Not started: the
  person didn't trust its folder in Dure`: turning it on asks them again at
  every run.
- **It stops at a sign-in**, or does nothing: each timed run still starts
  another agent. After three in a row without progress the schedule pauses
  itself, and `dure schedule list` says why and prints the command that
  resumes it. Clear the cause first where you can; `run-once` tries it.
- **Runs that started and never reported**, stuck at a prompt, a sign-in or a
  limit, done without a report, or waiting for the person:
  `dure schedule prune ID` lists them, and finished Chat runs, but no agent
  that is in use or was written to since its start. Read the list and its
  warnings about terminals; `--yes` looks again, removes those agents and
  keeps their worktrees, of which a clean one goes later, as below.
- **"Started" is not "done"**: a run's report says that its task finished
  (`dure schedule inspect RUN_KEY`). A status Dure can't read proves neither
  that the agent ended nor that it finished.

## Agents that rest

An agent a schedule started rests after 30 minutes without work, any other
after a day unless `dure runtime idle` says otherwise, and `dure ls` shows it
as `resting`. A message wakes it with its conversation, and `dure send` says
when it can't. `dure runs keep-awake NAME on` keeps one awake whose own
program has to keep running; set it `off` when that is over. Once a scheduled
agent has stopped, its worktree is removed only if it is clean and every
commit on it is on the default branch; the branch always stays.

## What a new agent needs

A run uses Chat where available. Read it with `dure runs show`. Otherwise
it needs a terminal. A schedule saved in the app with “New agents open in”
set to Terminal uses that choice. Both runtimes follow the same rest and
cleanup rules. For Chat, idle time follows the conversation.

If Claude reports `schedule_claude_project_trust_required`, run again with
the app open on the backend computer so Dure can ask the person.
`--no-worktree` needs `schedule.worktree_project_root_v1`. Sending to an
existing agent needs `schedule.agent_target_v1`. A schedule keeps its
project, provider, permissions, credentials and workspace policy when edited.
