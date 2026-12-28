# Dure: run

## Start another agent

```sh
# Uses the project containing the current directory.
dure run "implement user authentication"

# Keep a brief out of process listings. The CLI reads local UTF-8 input,
# even when the agent runs on another computer.
dure run --prompt-file brief.md
dure run --prompt-file - < brief.md

# Check for other live owners. New local terminal Runs claim the issue.
# A warning leaves the start in place. Numbers in the brief have no effect.
dure run --issue 245 --prompt-file brief.md

# Select a registered project by stable ID or a directory within its root.
dure run --project project-id --provider codex "implement feature X"
dure run --path /workspace/project "run the full test suite"

# Open in one connected-client Space. ID is preferred; an exact unique name
# is also accepted. dure spaces list prints each Space's ID and name.
dure run --space Build "investigate the failing test"

# Start the provider on a model and reasoning effort other than the ones its
# own configuration selects, as dure schedule create --model/--effort does.
dure run --provider codex --model MODEL --effort EFFORT --name migration-review "review the migration"

# Lead a team toward one goal: the prompt is the goal and the CLI prepends
# the bundled lead brief (dure skills get dure-lead).
dure run --project project-id --provider claude --lead "close the three open onboarding issues"
# Same, but every worker pull request waits for your approval before it merges.
dure run --project project-id --provider claude --lead --merge-policy review "close the three open onboarding issues"

# A fresh backend has no implicit client registry. Register the repository once;
# --path defaults to the current directory and --name defaults to the stable ID.
dure projects register project-id
dure projects register project-id --path /workspace/project --name "Project"
dure projects register --help
```

`--lead` turns the Run into a lead: it splits the goal into GitHub issues, starts
one worker Run per issue in its own worktree with a standard brief, tracks the
workers, merges the pull requests that pass and ends with a report.
`dure skills get dure-lead` holds the loop and the worker brief; the lead itself
creates no new state. `--merge-policy review` keeps workers from merging: each
pull request waits for a GitHub approval or the `lead:approved` label before the
lead merges it, and that rule is in every worker brief from the first dispatch.

`--project` and `--path` are mutually exclusive. Both select an existing backend
registration. `--project` takes the project's name when exactly one project has
it, its ID, or the first 6 or more characters of an ID that `dure projects list`
shows short; a name or beginning that fits several projects is refused with each one. `--path` selects the deepest registered project containing that
directory; it does not register a project or change the Run's working directory
to a child folder. With no selector, the current directory selects the project.
An unregistered path fails before a Run is created. Check `dure projects list`,
register explicitly with `dure projects register`, then retry using the same
Run idempotency key. Repeating the failed Run alone cannot add the registration.

`projects register` requires a stable ID of 1–64 lowercase letters, digits,
dots, underscores or hyphens, starting and ending with a letter or digit.
`--path` defaults to the current directory; local relative paths are resolved
there. SSH paths must be absolute on the selected backend and are not resolved
against the CLI host. `--name` defaults to the ID. Use `--backend ID` (or
`DURE_BACKEND_PROFILE`) consistently for registration and Run, `--json` for a
structured result (its `source.backend` reports the backend identity and
`capabilityCount`; add `--verbose` for the full capability list), and
`--deadline-ms N` for a 1–10000 ms request deadline (default 2500). Registration creates no Run, pane or worktree. Nested help,
including `dure projects register --help` and `-h`, works offline.

The CLI previews and then applies one durable backend plan, so retries reuse
the same operation instead of creating a second agent.

A Run into a folder that its provider doesn't trust yet doesn't start: Dure asks
the person in its main window, for a server in the app on the computer that added
it. The phone paired with that computer asks too. The receipt's error is
`agent_spawn_waiting_for_folder_trust`. Once they trust the folder, the agent
starts with its brief by itself, so don't run the command again;
`dure runs show AGENT_ID` says where it stands. If they don't trust it, the Run
ends with `agent_spawn_folder_not_trusted`. Only they answer: never try to.

Where Dure can't ask (no app is open there, that backend is older, or Dure can't
edit the provider's settings), a Claude Run stops at Claude Code's own folder-trust prompt before it reads
anything; Dure holds the brief in the session's Host. The receipt ends `prompt_delivery_uncertain` with
`agent_spawn_prompt_behind_workspace_trust` and `dure ls` shows
`folder_question` (`input_required` on a backend reached over SSH). Only
the person answers it, in the agent's pane in the app; once the folder is trusted
Dure types the held brief, so don't send it again unless `dure runs show` says that the agent never got it. Antigravity asks again in every folder, so Dure records a worktree it
makes inside the repository's main folder as trusted there when that login
already trusts that folder. On Windows a number key as the person's answer still drops
the held brief when Dure can't see the question in the terminal, or when the program
wrote something just before the key: if the agent then rests at an empty prompt, send it. On a Host
older than the hold the receipt ends `retry_required` instead: retry once trusted.
A Codex Run whose account's login is missing or expired stops the
same way at Codex's sign-in screen, with `agent_spawn_prompt_behind_login`
and a `login` startup gate. A Claude Run on such an account gets the same
error and gate after Claude fails the prompt's turn at sign-in; Claude does not
retry that turn, so send the prompt again after signing in with `/login`.
A Codex Run with a hook that is new or changed stops at Codex's question about
it ("Hooks need review"), with `agent_spawn_prompt_behind_hook_review` and the
gate `hook_review`: the person answers it in the session, and Codex then submits
the prompt.
With `--json` the receipt's `summary.startupGate` names the gate, and
`summary.error.message` gives the commands that show a person the waiting
terminal and says what becomes of the brief once they answer.
A Codex Chat Run has no sign-in screen: when Codex says its login is signed out,
the command is refused with `codex_app_server_credential_unavailable` and no Run
is made. A login that fails only at the launch ends the receipt `retry_required`
with the same code, and the output says how to start on another account or keep
the Run.

Generated worktrees inside a checkout are excluded through Git's local
`info/exclude`, shared by interactive and scheduled Runs. This preserves tracked
ignore files and the index; files already tracked before the fix stay tracked.

Pane placement is a separate client-only result. When a person runs the command
in a plain Hmux terminal pane, omitting `--space` opens the Agent in the same Space. The client prefers
splitting the invoking pane right or below, targeting at least 480×300 px per
pane. If neither split fits, it chooses another fitting pane. A full Space uses
the best available split; this does not create another Space or rearrange the
existing layout. Explicit split directions and drop positions are respected.
A worker explicitly placed in its lead's Space joins the lead's worker column, a grid
beside the lead. Once one more worker would make those cells smaller than
about 220×160 px, `dure run` gives the new worker no pane: it exits 0 with
`presentation.state: background` and `reason: worker_column_full`, the worker
keeps running, and the lead's pane header counts it as "+N workers", which
opens the lead's workers in Work. `dure runs open` still places it.
An agent started by another agent opens no Space pane by default and appears in
Work under its lead. Pass `--space` to open a pane. Closing a pane never stops
its agent. Outside a provable pane, the Run remains headless. A headless Run uses the
provider's chat runtime when the host has one and has no Session; read it with
`dure transcript <agent-id>`, inspect it with `dure runs show <agent-id>` and
wait for its next finished turn with `dure wait <agent-id>`, not `dure read`. A local Run the connected app adopts stays a terminal
session, unless `--runtime chat` asks for its chat runtime; the app lists either without a pane.
If that exact Session
is visible in multiple Spaces, specify `--space`; Dure will not guess. A pane
failure never replays or stops a successful Run: `dure run` exits 3 with
`presentation.state: failed`, and the agent keeps working headlessly, so do not
start it again. Exit 4 means the start was made but waits, mostly for a person at
a first-run question: don't start another agent for the task, and read
`summary.error` and `startWait`. Exit 2 is reserved for a backend failure before any receipt
confirmed a Run. `presentation.error.message` gives the `dure runs open` command
that opens its pane.

A headless Run asks for approvals as any other does, and waits until a person
answers. `dure transcript <agent-id>` ends with what a chat agent waits for. A
person answers it in the Dure app, on a computer or phone connected to that
backend; no `dure` command does. A `dure send` joins the running turn or waits for
the next one, and the request stays open. So tell the user what is asked, and go
on with other work. A terminal agent is answered in its terminal, or with
`dure send-keys … --ignore-draft` when the user asks you to. Never answer a
question whether to trust a folder, also when asked: only the person does.

When nobody can answer, the user chooses at launch what the Run does without
asking. Ask them; don't widen it yourself:

- `--permission-override require_approvals`: none of the provider's usual
  approvals is skipped.
- `--permission-override auto_edit`: edits in its work folder are approved; the
  provider still asks for what its own rules hold back.
- `--permission-override bypass_approvals`: approval prompts are skipped. This may
  also turn the provider's sandbox off; for Codex it does.

A provider that doesn't have the mode refuses the Run. Without the option the Run
uses the backend's default for that provider (`dure provider-defaults get`). A
person can change the mode later in the app, which restarts the agent on the same
conversation. When they ask you to,
`dure runs resume AGENT --permission-override MODE --confirm-restart` does the same:
between turns, with its conversation, account, model and effort. While the agent works
the backend refuses and stops nothing. A resting agent is woken first; a cloud agent
keeps its mode.

A Codex agent that asks even before `ls` or `git rev-parse` runs on a host where
Codex can't start its sandbox, so every command in it fails. Ubuntu 24.04 is one
until its AppArmor allows the sandbox. `codex sandbox -- true` (with Codex
0.128, `codex sandbox linux -- true`) fails on such a host, often with a `bwrap`
error. `dure run` checks this before the Run starts and says why on stderr, and
in `hostWarnings` with `--json`. Tell the user: fixing the host needs them.
`auto_edit` alone doesn't help there, since it uses the same sandbox.

A Claude terminal agent you start works without Code Mode while its account hasn't
agreed to it, even where Dure's setting turns it on: nobody is there to answer Claude's
question. The same holds for `dure run` in a cron job or script, where none of its
streams is a terminal. `dure run` says so the same way. If such a script's start
first waits until the user trusts its folder, it goes on as the user's, and Claude asks.
To agree once for the account, the user starts a Claude terminal agent on it in the app
and answers Yes there; never answer it for them.

Bare `dure spawn` is a deprecated compatibility entry point to the same path;
`spawn preview`, `spawn apply`, and `spawn status` remain the low-level durable
service commands. Legacy option-style calls that relied on an implicit
dedicated worktree must pass `--no-worktree` for current project-root behavior;
Dure does not silently change worktree ownership.

Use the compatibility-only reuse action when an existing pane must follow its
durable managed rehost successor:

```sh
dure spawn --reuse --project Project --name agent-name --agent codex \
  --prompt "continue" --idempotency-key reuse-agent-1
```

This action requires a running Dure client. It reuses one exact existing Agent
or its durable successor and never falls back to a new Agent/provider launch.
Missing, ambiguous, incomplete, or changed lifecycle evidence fails closed.
