# Dure: run

`dure run --help` has the options, what the receipt holds, each exit code and
what a person or a command can answer for an agent; `dure projects register
--help` has registration. This page has the starts agents make most, and what
to do when a start doesn't begin its work.

## Common starts

```sh
# In the project that contains the current directory.
dure run "implement user authentication"

# A brief from a file or standard input, off the command line.
dure run --prompt-file brief.md
dure run --prompt-file - < brief.md

# Its own checkout and branch; --issue names who else holds the issue.
dure run --worktree fix-245 --issue 245 --prompt-file brief.md

# Another registered project, by name or ID, or by a directory inside it.
dure run --project PROJECT --provider codex "implement feature X"
dure run --path /workspace/project "run the full test suite"

# A model and reasoning effort other than the provider's own choice.
dure run --provider codex --model MODEL --effort EFFORT --name migration-review "review the migration"

# With a pane in one Space of the app (dure spaces list).
dure run --space Build "investigate the failing test"

# A lead for one goal; with review, its workers' pull requests wait for approval.
dure run --lead --merge-policy review "close the three open onboarding issues"

# Once, where the backend doesn't know the repository yet.
dure projects register project-id --path /workspace/project
```

## When a start doesn't begin its work

The command says what happened and, where it knows, what to do. With `--json`
a receipt has the same in the field named here:

- **An option it refuses** is named in one line on stderr, also with `--json`.
  Nothing started, and no retry key is printed: correct the option.
- **Exit 1**: the receipt is not `succeeded`, and says why (`retry_required`, a
  folder the person didn't trust).
- **Exit 2 with a `Retry key`**: no receipt confirmed a start
  (`error.message`). Run the same command again with that
  `--idempotency-key`: it resumes the one start and makes no second agent. For
  a project the backend doesn't know, register it first.
- **Exit 3**: the agent works; only its pane did not open.
  `presentation.error.message` gives the `dure runs open` command that opens it.
- **Exit 4**: the start was made and waits, mostly for the person: whether to
  trust the folder, a sign-in, Claude's Code Mode question, Codex's question
  about new hooks. They answer, in the app or in the agent's terminal.
  `summary.error.message` says what becomes of your brief: mostly the agent
  takes it by itself once they have answered, so don't send it again then.
  `dure runs show AGENT_ID` says where the agent stands. Send the brief when
  it says that the agent didn't get its first prompt, or when the agent rests
  at an empty prompt after their answer.

## Approvals while it works

An agent you start asks for approvals as any other does, and waits until the
person answers: in the app for a Chat agent, which no `dure` command answers,
and in its terminal for a terminal agent. `dure transcript AGENT_ID` ends with
what a Chat agent waits for. Tell the person what is asked, and go on with
other work.

When nobody will be there to answer, the person chooses before the start what
the agent may do without asking; don't widen it for them:
`--permission-override require_approvals`, `auto_edit` or `bypass_approvals`,
which can turn the provider's sandbox off too. Later, on their word,
`dure runs resume AGENT --permission-override MODE --confirm-restart` changes it
between turns.
