import { RUN_ACCOUNT_HELP } from "./run-account-help.mjs";
import { RUN_HEADLESS_HELP } from "./run-headless-help.mjs";
import { RUN_PROMPT_HELP } from "./run-prompt.mjs";
import { RUN_LAUNCH_SELECTION_HELP } from "./run-launch-selection.mjs";

export const SPAWN_USAGE = `Usage: dure spawn preview (--project PROJECT | --path PATH) --provider ID --name NAME --idempotency-key KEY (--no-worktree | --worktree NAME [--base-commit SHA] [--branch REF] | --base-commit SHA --branch REF) [--account ACCOUNT_ID|default] [--model MODEL] [--effort EFFORT] [--setup-command COMMAND] [--prompt TEXT | --prompt-file PATH] [--permission-override require_approvals|auto_edit|bypass_approvals] [--skip-permissions] [--parent AGENT | --parent SESSION_ID --parent-workspace ID | --no-parent] [--backend ID] [--json] [--verbose]
        dure spawn apply --operation-id ID --plan-token TOKEN --expected-sequence N [--prompt TEXT | --prompt-file PATH] [--backend ID] [--json] [--verbose]
        dure spawn status (--operation-id ID | --idempotency-key KEY) [--backend ID] [--json] [--verbose]`;

export const RUN_HELP = `dure run   Start an agent

Usage:
  dure run "Review the tests"
  dure run --worktree fix-12 --prompt-file brief.md
  dure run --provider codex --model MODEL --effort EFFORT "Review"

Without --worktree, a local agent shares your checkout at the project root;
use --worktree for edits. From an agent, omit --space for no pane. Closing
a pane leaves the agent running.

Task and folder
${RUN_PROMPT_HELP}
  --project, -p PROJECT  Name, ID or ID prefix (6+) from dure projects list.
  --path PATH      Choose the registered project containing PATH. On SSH
    give an absolute path. Local paths start here.
  --backend ID     Select a backend profile. See dure profiles list.
  Dure defaults to the enclosing project or registers this folder on acceptance.
  Home, a filesystem root and ~/Dure/Agents/ give a separate No-project folder.
  --worktree NAME  Make a checkout on a new branch agent/NAME.
  --no-worktree    Explicitly share the project root.
  --branch REF     Override the new branch name.
  --base-commit SHA  Start at this commit (default HEAD).
  --setup-command COMMAND  Run in the new worktree before launch (terminal only).
  --name NAME      Set a name. Defaults to the worktree name or a unique
    handle from the task.

Provider and account
  --provider ID    Default claude, or codex with --cloud.
  --provider auto  Takes the service with the most usage left. Uses the
    selected computer and its allowed logins. Omit --account. The agent
    must support your model, effort and permissions. With --cloud-if-possible
    it stays on that computer. --cloud requires a named provider.
${RUN_ACCOUNT_HELP}
${RUN_LAUNCH_SELECTION_HELP}

Pane and permissions
${RUN_HEADLESS_HELP}
  --when-room      Wait until computer and login have room (dure runs queue).
  --now            Start right away even when memory is short.
  --send-delivery inbox  Make every dure send a tracked inbox message.
    Requires a terminal. No fallback to typing or later change.

Children and leads
  The local caller's Session or Chat agent ID is the default parent.
  --parent AGENT   Name, Agent ID or Session ID on this backend.
  With --parent, the new agent belongs to that parent and sends its answers there, outside your conversation.
  --parent-workspace ID  Pair with --parent SESSION_ID from dure ls.
  --no-parent      Record no parent.
  --notify-batch DUR  Hold other agents' messages for one digest (30s to 2h).
  --notify all|attention|none  Tell parent all results (default), skip finished
    turns and resting stops, or none.
  --ephemeral      Remove idle agent after observed PRs merge and a grace period
    (default 30m). Keep worktrees and history.
  --issue N  Check local Git claims if supported. Other owners don't block
    a start. Fresh terminals with automatic retry keys also claim it.
  --hand-off "BRIEF" [--with CHILD...]  Give away a task and up to 32
    workers. With --issue the sole idle direct owner takes it.
  --reporter AGENT  Tell a reporter where to write. Repeat per agent.
    Only the recipient gets details after line one. Keep secrets out.
  One child per episode. Repeat after a lost reply. Check uncertain writes.
  [--lead [--merge-policy auto|review]]  Start a lead to divide the goal
    (dure skills get dure-lead). Workers merge green PRs by default. With
    review the lead waits for GitHub approval or a person's lead:approved label.

Cloud
  --cloud  Run a text task in Codex Cloud or with --provider claude (Claude may
    upload all branches and puts file prompts on the command line; keep secrets out).
  --cloud-if-possible  Use cloud if ready, else run here (project default may set
    this; retry key keeps the choice).
  --here   Keep work needing local tools or logins here.
  --list-environments  With --cloud, list Codex choices without starting.
  --env NAME|ID|default  Pick a Codex environment or reset to Default (else reuse
    last choice for this project and login).
  --push, --no-push  Publish or keep private (default: push for private repos;
    public pushes can't be undone — request only if asked).
  Setup and publication    dure skills get dure cloud

Receipt and retries
  --idempotency-key KEY  One per start; if omitted, save Retry key from stderr.
    A new key can start a second agent.
  --deadline-ms N  Limit lookup, preview and launch to 1-60000 ms each. Preview
    waits 15 seconds and retries once on timeout by default; N skips that retry.
    The profile's deadlineMs (10 seconds by default) still caps the launch;
    Dure never retries launch automatically.
  --json     Print summary first, then the receipt and pane result.
  --verbose  Add full backend capabilities.
  -h, --help Show help without starting.

Exit codes
  0  Started.
  1  Read the failed receipt for the next step.
  2  No confirmed start. Fix bad options. If uncertain, repeat the same
     command with the same --idempotency-key to resume that plan.
  3  Started without its pane. Use the printed open command.
  4  Start recorded, waiting for a person. Follow summary.error and startWait.
  On 3 or 4 never start another. Check dure runs show NAME. Resend the
  task only when instructed.

Examples and receipts   dure skills get dure run
Parent messages         dure skills get dure children
Account selection       dure skills get dure accounts

Legacy forms (no --lead)
  dure spawn [run options] [prompt | --prompt-file PATH | -]
  dure spawn --reuse --project PROJECT --name AGENT [--agent PROVIDER | --provider PROVIDER]
             [--prompt TEXT | --prompt-file PATH] [--window-label LABEL] [--idempotency-key KEY] [--json]
  --reuse continues an agent.`;
