# Dure: run

`dure run --help` lists options and exit codes. For registration see
`dure projects register --help`.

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

Chat waits for the person to answer in the computer or phone app. No CLI
command can answer. Read the question with `dure transcript AGENT_ID`,
tell the person and continue other work. The person answers terminal
prompts in the terminal. Use `dure send-keys --ignore-draft` only at their
request. Never grant folder trust.

When nobody will be there to answer, the person chooses before the start what
the agent may do without asking; don't widen it for them:
`--permission-override require_approvals`, `auto_edit` or `bypass_approvals`,
which can turn the provider's sandbox off too. Later, on their word,
`dure runs resume AGENT --permission-override MODE --confirm-restart` changes it
between turns. Changing the mode in the app restarts the agent in the same
conversation.

## Folders and names

For an explicit project or path, register the project first with
`dure projects register ID --path PATH` on the same backend. A path inside
it selects its root. Without either option outside a registered project,
Dure registers that exact directory on acceptance. A No-project agent uses
`~/Dure/Agents/<name-at-start>-<8 hex>/` on the execution computer.
Removal leaves the folder. Dure creates no repository or Space.

`--name "Phone messages"` gives the handle `phone-messages`. A name with no
Latin letters or digits gives `agent`. The app prefers your name to the
provider title. Without a name or worktree name the handle comes from the
task, unique among live agents on the backend. The first line titles the
agent until renamed. A child appears under its lead in Work.

File and stdin prompts keep text off the caller's command line. The file
is local even with `--backend`. For cloud publication and Claude's command
line see `dure skills get dure cloud`.

As for schedules, use the provider's own model and effort values. Dure
doesn't check them against a list.

`--issue` checks only a number you give explicitly. A handoff can start one
new child during a load episode. It asks for its own approvals.
`--lead` adds instructions to the prompt only. The lead makes tracked issues,
starts a worker in a worktree for each, watches their work and reports.
With `--merge-policy review` every brief tells its worker to leave merging
to the lead after a person approves.

## Read the JSON receipt

`place.path` names the folder. `summary` gives `agentId`, `sessionId`,
`workspaceId`, `panelId`, `spaceId`, receipt `state`, pane `presentation`,
`interactionProfile`, `permissionMode`, `permissionOrigin` (`override`,
`backend_default` or `backend_fallback`), `parent`, `parentAgent`, `sendDelivery`, `startupGate` and
`error`. Unknown values are null. Errors give stage, code, detail and next
step when known. Gates include `login`, `workspace_trust`, `code_mode` and
`hook_review`. When the CLI sees Claude waiting before the receipt says so,
`startWait.on` names login, code_mode, approval or terminal.
The full receipt, presentation and any registration follow. `source.backend`
gives the identity, protocol and `capabilityCount`.

If even `ls` needs approval, check stderr or `hostWarnings`. On Ubuntu 24.04
AppArmor can block Codex's sandbox. Test with `codex sandbox -- true` on that
host. Ask the user to fix it. `auto_edit` alone won't help.
