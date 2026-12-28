import { RUN_ACCOUNT_HELP } from "./run-account-help.mjs";
import { RUN_HEADLESS_HELP } from "./run-headless-help.mjs";
import { RUN_PROMPT_HELP } from "./run-prompt.mjs";
import { RUN_LAUNCH_SELECTION_HELP } from "./run-launch-selection.mjs";

export const SPAWN_USAGE = `Usage: dure spawn preview (--project PROJECT | --path PATH) --provider ID --name NAME --idempotency-key KEY (--no-worktree | --worktree NAME [--base-commit SHA] [--branch REF] | --base-commit SHA --branch REF) [--account ACCOUNT_ID|default] [--model MODEL] [--effort EFFORT] [--setup-command COMMAND] [--prompt TEXT | --prompt-file PATH] [--permission-override require_approvals|auto_edit|bypass_approvals] [--skip-permissions] [--parent AGENT | --parent SESSION_ID --parent-workspace ID | --no-parent] [--backend ID] [--json] [--verbose]
        dure spawn apply --operation-id ID --plan-token TOKEN --expected-sequence N [--prompt TEXT | --prompt-file PATH] [--backend ID] [--json] [--verbose]
        dure spawn status (--operation-id ID | --idempotency-key KEY) [--backend ID] [--json] [--verbose]`;

export const RUN_HELP = `dure run — backend-owned Run + optional connected-client pane

Usage:
  dure run --hand-off [--issue N] [--reporter AGENT ...] (<prompt> | --prompt-file PATH | -)
  dure run --cloud --list-environments [--account ACCOUNT] [--project PROJECT | --path PATH] [--json]
  dure run [--project PROJECT | --path PATH] [--provider ID] [--name NAME]
           [--cloud [--env NAME|ID|default] [--push | --no-push] | --cloud-if-possible | --here | --worktree NAME [--base-commit SHA] [--branch REF] [--setup-command COMMAND]]
           [--account ACCOUNT_ID|default] [--no-recovery] [--ephemeral] [--when-room]
           [--model MODEL] [--effort EFFORT]
           [--runtime chat|terminal] [--send-delivery inbox]
           [--permission-override require_approvals|auto_edit|bypass_approvals]
           [--skip-permissions]
           [--space ID|NAME] [--idempotency-key KEY] [--backend ID] [--deadline-ms N] [--json] [--verbose]
           [--lead [--merge-policy auto|review]]
           [--parent AGENT | --parent SESSION_ID --parent-workspace ID | --no-parent]
           [--notify all|attention|none] (<prompt> | --prompt-file PATH | -)
  dure spawn [run options] [prompt | --prompt-file PATH | -]
  dure spawn --reuse --project PROJECT --name AGENT
             [--agent PROVIDER | --provider PROVIDER]
             [--prompt TEXT | --prompt-file PATH] [--window-label LABEL]
             [--idempotency-key KEY] [--json]

Options may follow the prompt before --. Unknown flags must go after -- or inside
a quoted prompt, and a separate command option after -- cannot follow prompt text.

--project selects a registered backend project by name or ID, or by 6+ characters of an ID
dure projects list shows short. --path selects the registered project containing the
directory; it does not register a project or change its root.
Without either selector, the current directory selects the containing registered project.
Outside registered projects, it registers and runs in that exact directory after acceptance.
From home, a filesystem root or ~/Dure/Agents/, it starts a No-project agent in
~/Dure/Agents/<name-at-start>-<8 hex>/ on the execution computer. That folder remains after
agent removal; no repository or Space is created. The execution folder prints once on stderr.
Local paths resolve from the current directory; SSH paths must be absolute on that host.
For explicit --project or --path, register the project first with
dure projects register <project-id> --path PATH, keeping the same --backend selection.
Use dure projects register --help for flags.
--cloud runs a text-only Work agent. The default is Codex Cloud with Codex CLI 0.179.0 or later.
Use --provider claude for Claude Code in the cloud. Start from a trusted, clean checkout
of GitHub's main branch with only published commits. Claude may upload history from all
branches. GitHub CLI must be able to read the repo. Even with --prompt-file, the backend
passes the initial task on the Claude Code command line. Keep secrets out of the task.
Use dure read NAME --json for the session link and any verified branch or PR.
Follow-ups are queued from standard input. Open Claude to
read replies or stop the remote session. Set up environments at https://claude.ai/code.
Only Codex accepts --env.
Codex starts from what's pushed to GitHub. When the project's repository on GitHub is private,
Dure asks the agent to push its changes to a branch that Dure names, unless the task says not
to publish. Otherwise, also when Dure can't tell, it asks for a push only if the task does.
For Codex, choosing Always for a repository in the app counts as private does.
--push adds a request to push to the task, --no-push one not to publish. A push to a public
repository can't be taken back: pass --push there only when your own task calls for it.
Dure brings the pushed branch into the project when the turn
ends, without changing its checkout. Otherwise the changes stay in the cloud. --json says what
Dure asked in summary.cloud.pushRequest, or null when it couldn't read that back. Dure sees
that a Claude agent is done only by its push or PR. Use --account to select
the login that owns the environment. --list-environments shows its published names and marks
the project choice with *. Use --env NAME or the complete published configuration ID, including
its scope. Omit --env to reuse the last successful choice for this project and login. Use
--env default to return to Default. Follow up with dure send, dure read and dure runs.
Local worktree, setup, permission, model, effort, terminal and inbox options do not apply.
--cloud-if-possible lets Dure choose: the cloud of the Run's provider when it can run the task, and
otherwise this computer, as without the option. One line says which and why. Dure goes by what it
can check: the project is on GitHub with everything pushed, the cloud was used for it before (Codex)
or is ready for it (Claude), an account has room, and no option needs a computer. It doesn't judge
the task, so leave the option out when the work needs this computer's apps, devices, services,
logins or system. Dure decides once, before the start, and a retry with the same key keeps the place.
Only when the cloud then refuses the task, and surely has nothing of it, does the task go on here, as
a new agent in place of the refused one. When Dure can't tell, it says so and starts nothing here.
A person can choose "Use the cloud when possible" for a GitHub repository in the app. A start that
names no place and no option that needs a computer then does the same without --cloud-if-possible.
Only the person can turn that on or off. --here keeps one task on this computer.
--worktree NAME starts a new branch in its own checkout: agent/NAME, or the name --branch gives.
A branch that already exists is refused before anything starts. Without --worktree a local
agent works in the project's root folder, beside whoever else edits there: name one whenever
the agent changes files.
--name NAME names the agent, in plain words if you like: "Phone messages" gets the handle
phone-messages, and a name without Latin letters or digits the handle agent. The app titles its
pane and rows with that name ahead of the provider's title; --worktree NAME without --name names
it the same. Without either, Dure makes a
short kebab-case name from the note, unique among live agents on that backend, and titles the agent
with the note's first line until someone renames it.
An agent started by another agent opens no pane and appears in Work under its lead; pass --space to open one. Closing a pane never stops its agent. When a person omits --space inside a plain Hmux terminal pane, the new pane opens in that Space.
${RUN_HEADLESS_HELP}
--runtime chat|terminal chooses the interface wherever the command runs, overriding those defaults.
chat stops before anything starts when the host has no chat runtime for the provider (it cannot
be combined with --setup-command); terminal never falls back to chat.
--send-delivery inbox makes the agent's durable inbox the only way dure send reaches it: every
dure send to it becomes a tracked message, options that only terminal input has are refused,
and nothing falls back to terminal input. The Run records the choice, and neither the agent nor a
prompt can change it; the person keeps typing in the terminal. An inbox needs a terminal session,
so it starts one (it cannot be combined with --runtime chat). summary.sendDelivery reports it.
${RUN_ACCOUNT_HELP}
The Run receipt executionProfile identifies the credential reference and generation.
${RUN_LAUNCH_SELECTION_HELP}
With --json the receipt starts with summary: agentId, sessionId, workspaceId, panelId,
spaceId, state (the Run receipt state), presentation (the pane outcome),
interactionProfile, parent, parentAgent, sendDelivery, startupGate (login, workspace_trust, code_mode or hook_review: stopped at
sign-in, its folder-trust prompt, its one-time Code Mode question or its question about new hooks) and error (stage, code and detail of the
failure when the Run stopped short, and in message what to do, if known: at a gate, the command that shows
a person the waiting terminal, and what becomes of the task once they answer); a value the receipt cannot vouch for is null. The full receipt,
presentation and registration follow unchanged. startWait is there when the CLI saw Claude wait for a person
at its start and the receipt did not say so yet: on is login, code_mode, approval or terminal (something else in its terminal). source.backend carries the backend
identity, protocol and capabilityCount; --verbose adds its full capabilities list.
The preview waits up to 15 seconds and retries once on timeout with the same key.
--deadline-ms N (1 to 60000) limits project lookup, preview and launch to N milliseconds
each and skips that retry. The backend profile's deadlineMs (10 seconds by default) still caps the launch.
The CLI never retries the launch automatically.
Exit 0 the Run succeeded; 1 its receipt did not succeed; 2 the backend or request failed
before a receipt confirmed a Run (retry with the same --idempotency-key, which resumes
that one plan); 3 the Run succeeded but its pane did not open. On 3 the agent keeps
working headlessly: do not start it again; presentation.error.message gives the command that opens its pane.
4 the start was made but waits, mostly for a person: at sign-in, a folder-trust prompt, Claude's
Code Mode question or Codex's question about hooks. Do not start another agent for the task:
summary.error (and startWait) says what it waited for and what to do. The receipt keeps that answer,
so follow the agent with dure runs show, and send the task or run the command again only where
summary.error says so.
${RUN_PROMPT_HELP}
Run from inside an agent's terminal pane on the local backend, the new Run records that
agent's exact Session as its parent (summary.parent in --json); run from a Chat agent's
tool shell, it records that agent's ID (summary.parentAgent). --no-parent records none.
With --parent, the new agent belongs to that parent and sends its answers there, outside your conversation.
--parent links another agent on the same backend by name, Agent ID or Session ID through
the app's Agent list; with --parent-workspace it takes a Session and workspace as dure ls
shows them, whole or by their first 6 or more characters. The backend
records the parent Agent beside the Session its own records bind it to now, even when the
app hasn't shown a rehost yet (an older backend records what the caller names). An explicit
parent the backend can't record is refused before anything starts. The parent waits for
its children with dure wait --children next|any|all. Each time a child finishes a turn, needs
input or approval, stops on an error, exits or is stopped, the backend also tells the parent
in one short Message: what happened, the pull requests its answer names and the answer's
first paragraph. dure runs response CHILD prints the whole answer. A terminal parent gets it
in its Session's inbox and is woken; a Chat parent gets it as its next input.
--notify chooses which of those reach the parent: all (default), attention (everything but
finished turns and the stop of a resting child) or none. all and attention need a parent;
dure runs notify CHILD MODE changes it later.
--when-room puts the start in the target backend's waiting line and returns immediately
with its position and wait reason. It starts automatically with the chosen permissions,
account and model once this computer and an allowed login have room. Manage queued work
with dure runs queue [list|start|up|remove|limit].
--ephemeral opts the Agent into automatic cleanup once all observed PRs for it merge and it is
idle past the grace period (default 30m); workspaces, worktrees and conversation history are kept.
dure runs lifecycle AGENT [ephemeral|persistent] inspects or changes it later.
The link grants no control over either Run.
spawn --reuse reuses an existing Agent without creating a new provider.`;
