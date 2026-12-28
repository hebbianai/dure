# Dure: schedules

A schedule belongs to a backend and runs while the app is closed.
`dure schedule --help` has every command and option, when a schedule pauses
itself, and what `--agent`, `--no-worktree` and `prune` do; `dure runtime
--help` has when an idle agent rests.

## Start an agent at set times

```sh
dure schedule create --cron "0 9 * * 1-5" --timezone Asia/Seoul \
  --project project-id --provider codex -- "triage ready work"
dure schedule list
dure schedule runs [SCHEDULE_ID]     # each run: working, idle, waiting on a person, failed
```

Each run starts a new agent in a worktree of its own. `--no-worktree` runs in
the project's folder instead, for work that is not on code: such runs share
its files.

## Send a prompt to an agent that exists

```sh
dure schedule create --agent AGENT --cron "0 * * * *" -- "report where the work stands"
```

The prompt takes a turn of its own. While the agent works, has a question
open or stopped at a limit it waits, and a later one is merged into it;
`dure schedule runs` shows where each prompt stands, and why one was not
sent. A resting agent wakes for it. Once the agent was ended or removed, the
schedule turns itself off.

## Pause, change, try

```sh
dure schedule show ID                                     # prints its revision, N below
dure schedule set ID --disabled --expected-revision N     # pause; --enabled resumes
dure schedule set ID --cron "0 8 * * *" --expected-revision N
dure schedule run-once ID --expected-revision N           # one run now
```

Pause with `set --disabled` rather than deleting and creating again: the
schedule keeps its ID and its history. After an unclear answer, repeat the
command with the `--idempotency-key` it printed as `Retry key`.

## When a run doesn't do its work

- **It waits for the person**: a folder its provider doesn't trust, or a
  sign-in. `dure schedule runs` says which. They answer; runs that come due
  meanwhile are skipped.
- **The schedule paused itself** after three runs in a row without progress,
  and `dure schedule list` says why and prints the command that resumes it.
  Clear the cause first. A schedule the person turned off by answering
  "Don't trust" stays off until they say otherwise.
- **Runs that started and never reported**, stuck at a prompt, a sign-in or a
  limit: `dure schedule prune ID` lists them, and `--yes` removes them and
  keeps their worktrees.
- **"Started" is not "done"**: a run's report says that its task finished
  (`dure schedule inspect RUN_KEY`). A status Dure can't read proves neither
  that the agent ended nor that it finished.

## Agents that rest

An agent a schedule started rests after 30 minutes without work, any other
after a day, and `dure ls` shows it as `resting`. A message wakes it with its
conversation. `dure runs keep-awake NAME on` keeps one awake whose own
program has to keep running; set it `off` when that is over. Once a scheduled
agent has stopped, its worktree is removed only if it is clean and every
commit on it is on the default branch; the branch always stays.
