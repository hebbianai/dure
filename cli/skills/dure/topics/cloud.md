# Dure: cloud agents

```sh
dure run --cloud --list-environments --account ID --project api
dure run --cloud --account ID --env Build --no-push "Review the migration"
dure run --cloud --provider claude "Find the failing test"
dure read NAME --json
```

If Dure finds a private detail, it refuses `--cloud` and `--cloud-if-possible`
and names the line. Change the task or use `--here` to keep it on this computer.

A cloud agent works in Work with text only. Use `dure send` for follow-ups,
`dure read` for results and `dure runs show NAME` for status. Keep secrets out
of the task. Setup commands, permissions, models, effort, terminals and
inboxes require a start on a computer.

## Pick a login and environment

Codex Cloud needs Codex CLI 0.179.0 or later on the backend host. It sees
what's pushed to GitHub. Use the login that owns the environment.
`--list-environments` lists its published names and marks the project choice
with `*`. Only Codex takes `--env`. Give it a name or the **whole** published configuration ID,
including its scope. Dure remembers the last successful choice for this
project and login. Use `--env default` to return to Default.

Claude Code needs a trusted, clean checkout of GitHub's main branch and
GitHub CLI access to read the repository. Publish only what the task allows.
Claude may upload history from **all** branches. Use a checkout with only
published commits. Even with `--prompt-file`, Claude gets the initial task on
its command line. Set up environments at https://claude.ai/code.
Follow-ups queue through standard input. `dure read NAME --json` gives the
session link and any verified branch or PR. Open Claude to read replies or
stop the remote session. Dure sees completion only through a push or PR.

## What comes back

For a private GitHub repository Dure asks for a push to a branch it names,
unless the task says to keep changes unpublished. For Codex, choosing Always
in the app has the same effect. On a public repository or when privacy is
unknown, Dure asks only if the task does. `--push` and `--no-push` add
instructions to the task. A public push cannot be taken back.

`summary.cloud.pushRequest` in `--json` shows what Dure asked, or null if it
couldn't read that back. At turn end Dure fetches the pushed branch into
the project and leaves its checkout alone. Unpushed work stays in the cloud.

## Let Dure choose

`--cloud-if-possible` checks for a fully pushed GitHub project, previous
Codex Cloud use or Claude readiness, account room and options that require a
computer. Only a person can make this the default for a repository in the
app. It applies when you choose no place and need no computer-only option.

When Dure chooses this computer, the agent gets its own worktree from the
project folder's last commit. Outside Git, or before the first commit, it uses
the project folder. Use `--here` for local tools, logins or uncommitted changes
in the project folder.

With the repository default, unpushed work in the folder you start from, such
as your own worktree, keeps the task here. The new worktree then starts from
that folder's last commit. Commit what the agent needs first: uncommitted files
don't come along. With `--cloud-if-possible` the task can still go to the
cloud, and the start says what the cloud doesn't get.

With `--cloud-if-possible --worktree NAME`, the local branch is `agent/NAME`.
Dure names the cloud branch. In either place, the agent takes NAME unless
you pass `--name`. On its own, `--worktree NAME` keeps the task here.

The start says where it went and why. A retry with the same key finds the same
start, even if the default, your commits or your files changed. Dure substitutes a new agent here only after a definite cloud refusal
that left no task there. If uncertain, Dure starts nothing here. Check the
original start before doing anything else.
