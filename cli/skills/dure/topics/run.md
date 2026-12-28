# Dure: run

`dure run --help` has every option, what the receipt holds and each exit code,
and `dure projects register --help` has registration. This page has the starts
agents make most, and what to do when a start doesn't begin its work.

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

The command says what happened and what to do: on stderr, and in
`summary.error.message` with `--json`. In short:

- **A wrong option** is named in one line, and nothing starts.
- **Exit 2**: no receipt confirmed a start. Run the same command again with
  the `--idempotency-key` it printed as `Retry key`: that resumes the one
  start and makes no second agent. For a project the backend doesn't know,
  register it first.
- **Exit 3**: the agent works; only its pane did not open. The message gives
  the `dure runs open` command that opens it.
- **Exit 4**: the start was made and waits, mostly for the person: whether to
  trust the folder, a sign-in, Claude's Code Mode question, Codex's question
  about new hooks. They answer, in the app or in the agent's terminal. The
  message says what becomes of your brief: mostly the agent takes it by itself
  once they have answered, so send it again only where the message says so.
  `dure runs show AGENT_ID` says where the agent stands.

## Approvals while it works

An agent you start asks for approvals as any other does, and waits until the
person answers: in the app for a Chat agent, in its terminal for a terminal
agent. `dure transcript AGENT_ID` ends with what a Chat agent waits for. Tell
the person what is asked, and go on with other work.

When nobody will be there to answer, the person chooses before the start what
the agent may do without asking: `--permission-override require_approvals`,
`auto_edit` or `bypass_approvals`, which can turn the provider's sandbox off
too. Later, on their word,
`dure runs resume AGENT --permission-override MODE --confirm-restart` changes it
between turns.
