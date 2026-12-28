# Dure: recover

`dure runs --help` has every form of resume, move and switch-account, what
each preview and receipt means, and what to do after an answer that didn't
come back. `dure resume --help` does the same for a restart of the computer,
and `dure runtime --help` for the repair command a failed move returns.

## Find an agent that ran before

```sh
dure runs list                    # Run records, also without a pane and from before a restart
dure runs show worker             # its launch, runtime, last start and model, and the commands that fit it
dure runs open worker --space desk
```

`dure ls --alive` shows the Sessions that run now. `dure runs list` reads records:
its `launchState` is how the launch went, not proof that a process still
runs. A name selects an Agent the app lists before earlier Runs of that
name; where a name is ambiguous the refusal prints the command for each.
`open` places the runtime that exists and starts no provider.

## Start it again

```sh
dure runs resume worker                     # preview
dure runs resume worker --confirm-restart   # do it, with its conversation, project and folder
dure resume --all --dry-run                 # after a restart of the computer: what would be restored
dure resume --all
```

`dure resume --all` restores every agent whose Host is proven gone and lists
the rest with reasons. It replaces no Host that runs or doesn't answer.

- **Exit 75: it isn't finished.** With `continuation.finish`, run that
  command until it exits 0. With state `waiting`, the backend goes on by
  itself: check with the status command it printed and don't send the resume
  again.
- **An answer that didn't come back:** keep the status and retry commands
  you got. Inspect first, then run that exact command with every option it
  has, not a new resume by name.
- **Claude waits for a person at its start** (`startWait.on`): the resume
  succeeded. Don't repeat it: show the person that terminal.

## From a conversation ID

```sh
dure runs resume --conversation ID --provider claude                     # preview: says which Agent goes on
dure runs resume --conversation ID --provider claude --account ACCOUNT   # on another account
```

Run the Apply command the preview returns. An Agent that has the
conversation and whose session ended gets a new session and keeps its name,
folder, children and inbox. A session that still runs is refused and left
running. `--new-agent` starts another Agent on the conversation: nothing
ends the earlier one by itself, and where the receipt can tell which that
is, it prints the `dure stop AGENT --keep` that does.

**To change an Agent's account, use `dure runs switch-account`, also for a
lead, and don't stop or remove the Agent first:** a new Agent on its
conversation has none of its children or Messages.

## Move a conversation to another project

```sh
dure runs move worker --project api     # preview; then the Apply command it returns
```

For an idle or stopped Claude or Codex conversation, to a project on the same
backend. No file is copied or deleted, and the Agent keeps its claim. Every
answer ends with the command to run next, and that is the one to run:

- `Preview again` after activity since the preview, or a refusal that used
  up the plan; with `Switch to Chat` before it where the terminal
  conversation can't be moved.
- `Apply again` after a refusal that changed nothing.
- `Status` while the move finishes by itself: don't run the move again.
- `Resume in the source folder` when the session stopped and didn't start.
- `Apply/retry` after an answer that didn't come back: keep that exact plan.

A Claude Code session that still runs in the background is refused with the
`claude stop` command to run from another shell on the agent's computer.
Never force-stop a working Agent or edit project records to make a move
happen.

## A prompt in a Run without a pane

```sh
dure runs show worker --json                           # its Session and workspace
dure read SESSION --workspace WORKSPACE
dure send-keys SESSION Down Enter --workspace WORKSPACE --json
```

Read the prompt before you choose keys. The receipt proves that the keys
reached the terminal, not that the provider took the choice: read again.
