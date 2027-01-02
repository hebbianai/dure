import { AUTO_HELP, WORK_LEVEL_HELP } from "./contracts/work-levels.mjs";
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

Local runs share the project. Use --worktree for edits.
From an agent, omit --space for no pane. Closing it keeps the agent running.

Task and folder
${RUN_PROMPT_HELP}
  --project, -p PROJECT  Name, ID or prefix (6+) from dure projects list.
  --path PATH  Enclosing project. Absolute on SSH, relative to here locally.
  --backend ID  See dure profiles list.
  Default is the enclosing project, else register this folder on acceptance.
  Home, filesystem roots and ~/Dure/Agents/ get a No-project folder.
  --worktree NAME  New checkout on branch agent/NAME.
  --no-worktree    Share the root.
  --branch REF     Choose the new branch name.
  --base-commit SHA  Base (default HEAD).
  --setup-command COMMAND  Before launch in a new terminal worktree.
  --name NAME  Default is the worktree name or a unique task handle.

Provider and account
  --provider ID    Default claude, or codex with --cloud.
  --provider auto  ${AUTO_HELP}
    Omit --account and --cloud.
  --kind hard|medium|easy  Use only the target's list.
    hard    ${WORK_LEVEL_HELP.hard}
    medium  ${WORK_LEVEL_HELP.medium}
    easy    ${WORK_LEVEL_HELP.easy}
    --provider limits the list. Required with --account.
    --effort applies once. --model overrides --kind.
${RUN_ACCOUNT_HELP}
${RUN_LAUNCH_SELECTION_HELP}

Pane and permissions
${RUN_HEADLESS_HELP}
  --when-room  Wait for computer and login capacity (dure runs queue).
  --now  Start even if memory is short.
  --send-delivery inbox  Track every dure send in the terminal inbox.
    No typing fallback or later change.

Children and leads
  The local caller's Session or Chat agent ID is the default parent.
  --parent AGENT   Name, Agent ID or Session ID on this backend.
  With --parent, the new agent belongs to that parent and sends its answers there, outside your conversation.
  --parent-workspace ID  Pair with --parent SESSION_ID from dure ls.
  --no-parent      Record no parent.
  --notify-batch DUR  Hold other agents' messages for one digest (30s to 2h).
  --notify all|attention|none  All results (default), skip finished turns
    and resting stops, or none.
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
  --cloud-if-possible  Use the cloud if ready, else a new Git worktree from HEAD.
    --worktree NAME sets the local branch to agent/NAME. Dure names it in the cloud.
    Repos can default to this. The retry key keeps the choice.
  --here   Use the project folder for local tools, logins or changed files.
  --list-environments  With --cloud, list Codex choices without starting.
  --env NAME|ID|default  Pick a Codex environment or reset to Default (else reuse
    last choice for this project and login).
  --push, --no-push  Publish or keep private (default: push for private repos;
    public pushes can't be undone — request only if asked).
  Setup and publication    dure skills get dure cloud

Receipt and retries
  --idempotency-key KEY  One per start; if omitted, save Retry key from stderr.
    A new key can start a second agent.
  --deadline-ms N  1-60000 ms per lookup, preview and launch. Preview defaults
    to 15 seconds and one timeout retry. N skips the retry.
    The profile's deadlineMs (10 seconds by default) still caps the launch.
    Dure never retries launch automatically.
  --json  Summary, receipt and pane result.
  --verbose  Include backend capabilities.
  -h, --help  Show help.

Exit codes
  0  Started.
  1  Read the failed receipt for the next step.
  2  No confirmed start. Fix bad options. If uncertain, repeat the same
     command with the same --idempotency-key to resume that plan.
  3  Started without its pane. Use the printed open command.
  4  Start recorded, waiting for a person. Follow summary.error and startWait.
  On 3 or 4 never start another. Check dure runs show NAME. Resend the
  task only when instructed.

More help
  dure skills get dure run
  dure skills get dure children
  dure skills get dure accounts

Legacy forms (no --lead)
  dure spawn [run options] [prompt | --prompt-file PATH | -]
  dure spawn --reuse --project PROJECT --name AGENT [--agent PROVIDER | --provider PROVIDER]
             [--prompt TEXT | --prompt-file PATH] [--window-label LABEL] [--idempotency-key KEY] [--json]
  --reuse continues an agent.`;
