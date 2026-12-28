import { resolve as resolvePath } from "node:path";
import { parseArgs } from "node:util";
import { randomUUID } from "node:crypto";
import { checkedIdempotencyKey } from "./cli-options.mjs";
import { requestPastAdmission } from "./backend-admission.mjs";
import { backendCapabilityUnsupported, backendRequestFailure, isBackendRequestError } from "./backend-request-failure.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { isDureDomainIdV1, isDureProviderConversationRefV1 } from "./contracts/protocol-identity.mjs";
import { CommandExit } from "./process-exit.mjs";
import { collectAgentRuntimeCommand, nativeRehostLines } from "./agent-runtime-command.mjs";
import { collectManagedRehostNamed, managedRecoveryExitCode } from "./managed-rehost-named.mjs";
import { collectManagedRehostPreview } from "./managed-rehost-preview.mjs";
import { appPresentsAgentRuntime, presentAgentRunRuntime, presentAgentRuntime } from "./run-presentation.mjs";
import { refuseSharingByAgent } from "./account-conversation-sharing.mjs";
import { collectRunAccountSwitch, formatRunAccountSwitch } from "./run-account-switch.mjs";
import { formatAccountSwitchWaiting, parseStopProcesses, validWorkIds } from "./account-switch-wait.mjs";
import { switchAccountArgs } from "./run-account-target.mjs";
import { collectAgentProjectMove, formatAgentProjectMove } from "./agent-project-move-command.mjs";
import { createPreviewWait, previewTimeoutText } from "./agent-spawn-preview.mjs";
import { wholeProjectId } from "./project-selector.mjs";
import { collectAgentManager, collectAgentManagerChoice, formatAgentManager, formatAgentManagerChoice }
  from "./agent-manager-choice.mjs";
import { assertNoConversationProjectOptions } from "./conversation-project-options.mjs";
import { listRunRecords, resolveRunAgent, runtimeStateLabel, runtimeToActOn, withSelector } from "./run-agent-selection.mjs";
import { formatRunCandidates } from "./run-candidates.mjs";
import { collectConversationAgentResume, conversationAgentArgs, formatConversationAgentResume }
  from "./conversation-agent-resume.mjs";
import { agentRunningConversation, conversationHolders, earlierHolders, runningSessions } from "./conversation-holders.mjs";
import { collectRunConversationResume, formatRunConversationResume, newAgentNotice } from "./run-conversation-resume.mjs";
import { FOLLOW_PR_HELP, supportsReviews, followChecksLine, formatFollowChecks, requestFollowChecks, pullRequestCell, pullRequestLines, pullRequestObservationLines } from "./run-pull-requests.mjs";
import { CHILD_RESULT_NOTIFY_MODES, formatChildResultPolicy, formatFinalResponse, readFinalResponse,
  requestChildResultPolicy } from "./run-child-results.mjs";
import { formatKeepAwake, KEEP_AWAKE_SWITCHES, requestKeepAwake } from "./keep-awake.mjs";
import { formatRecoveryPin, RECOVERY_SWITCHES, requestRecoveryPin } from "./recovery-pin.mjs";
import { AGENT_LIFECYCLE_MODES, formatAgentLifecycle, formatRunLifecycleLine, requestAgentLifecycle } from "./agent-lifecycle.mjs";
import { firstPromptLines } from "./run-first-prompt.mjs";
import { cloudResumeRefusal, collectRunLaunch, formatLastStart, formatRunLaunch, noRuntimeReason, readRunReceipt } from "./run-launch.mjs";
import { formatTurnModel, readTurnModels } from "./agent-turn-model.mjs";
import { formatWaitingMessages, readWaitingMessages } from "./agent-waiting-messages.mjs";
import { formatRunRecovery } from "./run-recovery.mjs";
import { observeRunStatuses } from "./run-list-status.mjs";
import { formatAgentRename, requestAgentRename } from "./agent-name.mjs";
import { namedAgent, namedMessage, runCommandLine, runReference, supersededMessage, withAgentId } from "./run-reference.mjs";
import { restingFor } from "./resting-agents.mjs";
import { shortIds } from "./short-id.mjs";
import { isPermissionOverride } from "./permission-override.mjs";
import { startWaitLines, watchStart } from "./start-wait.mjs";

export const RUNS_HELP = `Usage:
  dure runs list [--cursor CURSOR] [--backend ID] [--json]
  dure runs show <agent> [--backend ID] [--json]
  dure runs rename <agent> NAME [--backend ID] [--json]
  dure runs open <agent> --space ID|NAME [--backend ID] [--json]
  dure runs resume <agent> [--permission-override require_approvals|auto_edit|bypass_approvals]
                   [--confirm-restart] [--backend ID] [--json]
  dure runs resume --conversation ID --provider ID [--agent AGENT_ID] [--account ACCOUNT_ID|default]
                   [--confirm-restart [--share-conversations]] [--backend ID] [--json]
  dure runs resume --conversation ID --provider ID --new-agent [--project PROJECT | --path PATH]
                   [--worktree PATH] [--name NAME] [--account ACCOUNT_ID|default]
                   [--idempotency-key KEY] [--confirm-restart] [--backend ID] [--json]
  dure runs move <agent> --project PROJECT [--backend ID] [--json]
  dure runs move <agent-id> --project PROJECT --move-plan PLAN --confirm-restart [--backend ID] [--json]
  dure runs switch-account <agent> --account ACCOUNT|default [--anyway]
                           [--confirm-restart [--share-conversations] [--when-idle [--timeout SECONDS]
                           [--without-background-work ID[,ID...]
                            [--stop-processes PID:START[,PID:START...]]]]] [--backend ID] [--json]
  dure runs switch-account <agent> --account ACCOUNT|default
                           --expected-operation-id ID --expected-revision REVISION [--backend ID] [--json]
  dure runs notify <agent> [all|attention|none] [--backend ID] [--json]
  dure runs recovery <agent> [on|off] [--backend ID] [--json]
  dure runs follow-pr <agent> [on|off] [--backend ID] [--json]  (also follow-checks)
  dure runs handover <agent> [--backend ID] [--json]   Start fresh from the agent's written handover
  dure runs compact <agent> [--backend ID] [--json]    Compact with a short summary
  Both take a local Claude agent name or ID and wait for its current turn to end.
  dure runs keep-awake <agent> [on|off] [--backend ID] [--json]
  dure runs lifecycle <agent> [ephemeral|persistent] [--backend ID] [--json]
  dure runs response <agent> [--backend ID] [--json]
  dure runs parent <agent-id|name|session-id>... (--parent AGENT | --no-parent | --run-parent)
                   [--backend ID] [--json]

<agent> is an Agent's name, project/name when two projects use that name, Agent ID,
Session ID or Run operation ID. An Agent in the app's Agent list comes before earlier
Runs of the same name. Text names the Agent and gives its ID once; --json keeps exact
IDs and commands.

Rename gives the Agent a name in plain words, such as "Phone messages": any language,
one line of up to 60 characters, cut there. Its backend keeps it, and list and show print it
(givenName in --json). Its worktree, branch, ID and the handle its Run started with
(name) stay as they were and still select it. Only a person changes a name a person
gave; from an agent's own shell, here or for a server's agent, the rename is that
agent's. The app shows the same name, and one given there is the backend's too.

Lists durable Run records, including headless Runs and earlier app/Host generations.
List and show add the pull requests the backend observed on each Run's own branch
(opened, closed, reopened or merged) and show checks while the pull request is open.
The pullRequests field in --json keeps the last known checks even after a close or merge.
List names any repository the backend cannot ask.
${FOLLOW_PR_HELP}
Show also prints the agent's manager when its backend keeps manager links: where a
person put it, otherwise the parent its Run recorded (managerLink and manager in --json).
It says when the agent was last started and what started it, where its backend records
that (runtime.projectionContext.lastStart in --json).
For Claude and Codex it names the model and effort the agent's latest turn ran on, as
the provider recorded them, and warns when that is not the model the agent is set to
(turnModel in --json: latestTurn, selected, and differs for the warning).
When the Host is gone and another agent runs the conversation, show names that
agent instead of reporting its turn on the superseded Run (supersededBy in --json).
It counts messages that wait behind a handover or may not have arrived (waitingMessages in --json).
For a Run that did not launch, show names the launch state, the stage and the error, and says when it
waits for the person to trust its folder (launch in --json). It prints the open, switch-account and
resume commands only for an Agent whose runtime the backend has recorded, as they are refused without
one. Switch-account and resume read such an Agent's runtime once more before they refuse, and go on if
the backend has recorded it since; otherwise they say how far its launch got.
List shows recovery (on/off) and current liveness (alive/resting/exited); either is
unknown when its backend cannot report it. These are recovery and liveness in --json.
An agent that rests was stopped while idle and keeps its conversation; LIVE says for
how long (restingSinceMs in --json), and a message starts it again where it can.
launchState describes the original launch, not current process liveness.
List and show report what became of a held first prompt (firstPrompt in JSON).
List is bounded to 64 records; continue with nextCursor until null. A name shared by
several listed Agents, or by several Runs when no listed Agent has it, is refused
with a command that selects each candidate. A
retry_required or failed launch whose Agent never got a runtime does not make
its name ambiguous.
Agents launched, resumed or imported by the app have no Run record. Every action
but notify selects them too, and the backend confirms each. A Session ID also
resolves through the backend's own binding when the app no longer lists it, for
example after it lost its panes; dure ls --alive lists live Session IDs. Show reads the current runtime selection.
Open attaches that existing runtime and never launches a provider; without a Run
record it needs a Terminal Agent and an app that supports it, and reattaches a
live Session after the app lost its panes. Resume previews exact local recovery; add
--confirm-restart to execute and publish it. A confirmed stopped source waiting
for a deferred target, as a hibernated terminal or Chat Agent is, uses backend
wake. A running terminal Agent restarts between turns with its conversation; while
it works the backend refuses and nothing waits, and Restart now stops its step. An
older backend restarts it at once. An ended native source uses native rehost; a closed, stopped Agent
restarts through the app's backend transition.
A Chat Agent uses the same backend recover as the app: it relaunches a provider
that ended and leaves a running one as it is, so repeating it is safe. An Agent
whose runtime change, such as an account switch, did not start its provider
(repair_required) restarts as it was before that change through the app's repair.
With --permission-override, resume restarts an Agent that runs or was stopped in
that permission mode, as the app's permission choice does, and keeps its
conversation, account, model and effort. While it works the backend refuses and
stops nothing. An Agent that runs in that mode already is left alone; one in
the cloud keeps its mode. The person chooses the mode.
All preserve the conversation without an open app, and a Claude or Codex terminal
Agent goes on with the model and effort of its latest recorded turn. On an SSH
backend, wake, restart, repair and Chat recover run from here; a native rehost
runs on the backend's host. An Agent removed with dure remove cannot restart in place; resume
names its conversation for resume --conversation, which continues it in a new Agent.
Resuming an Agent retains its original project and working folder, and refuses
--project, --path and --cwd. Use runs move for an idle or stopped Claude or Codex
conversation on the same backend. Move previews first and returns an exact Apply
command requiring --confirm-restart. Live sources require the exact observed idle
revision and output position; new activity invalidates the preview. Claude Terminal moves require
CLI 2.1.223 or later and unambiguous exact history. Original checkout claims are retained.
Chat and Terminal moves preserve their mode. Unobservable sources remain unsupported.
No project files are copied or deleted. The selected backend owns both projects.
A retained record alone cannot recover a source whose conversation or native
recovery metadata is unavailable after reboot.
Retain resume's exact status/retry commands after an uncertain response; do not
repeat a name-based resume. Wake retains the operation ID, journal revision and
request key, and publishes through the backend. Run a separate publish command
only when returned for native rehost. Native rehost waits up to a minute for an
operation Hmux is still applying. A resume is finished, with ok true and exit 0,
only after the native rehost and its binding publication both complete. If Hmux
is still applying it, resume returns ok false, state running and exit 75 with its
finish/status/publish commands; do not act on the Agent until it is finished.
A resume that started Claude also watches that it gets past its start, usually a few
seconds and at most 45. If Claude waits for a person there, the resume still succeeded
and is not repeated: text says what it waits on and how to show it to them, and
startWait.on in --json is login, code_mode, approval or terminal (something else).
Finish waits on that exact operation and publishes it once; it never starts
another, so repeat it until it exits 0. While Hmux holds a restart for the
Agent's source, resume previews and continues that operation instead.
If the backend goes on with a restart or a switch by itself, as while it waits for the old
session to stop, the command returns state waiting and exit 75 with its status
command; do not send it again.
Use open after recovery to place the pane. --space takes a Space ID or its name; dure spaces list
prints both.
For live Session observations use dure ls. Use the Session/workspace from show
with dure read <session-id> --workspace ID or dure send <session-id> --workspace ID.

Resume --conversation continues an exact provider conversation in the Agent that has
it: the one the backend recorded, or whose session on this computer runs or last ran it.
When that Agent's session has ended, the same Agent gets a new session, on its own
account or the --account given, and keeps its manager, children, inbox, goal and name.
A session that still runs is refused and left running: to change its account, use
switch-account, and don't stop the Agent first. Several Agents on one conversation are
refused and listed, each with the command that continues it; --agent chooses one.
The preview says which Agent goes on; its Apply names that Agent with --agent (--agent
none when it found none) and is refused if it no longer has the conversation; run it
again after an uncertain response.
A new Agent is started when no Agent has the conversation, for example after the Agent
was removed, or with --new-agent. If an Agent in the same folder ended without anyone
recording its conversation, as in a reboot, it may be that one, so it is named and
nothing starts without --new-agent; --agent says that it is that one. A backend that
can't say which Agent has it starts a new one, and the preview and stderr say so.
--name, or a --project, --path or --worktree that isn't the Agent's own, needs
--new-agent while an Agent has the conversation. The new Agent's receipt then names the
dure stop AGENT --keep that ends the earlier one (continuation.stopEarlier in --json).
--provider names the provider that owns the conversation. For a new Agent --project or --path
selects the registered project; without either the current directory selects it.
It runs as a terminal session in the project's root folder, or with --worktree in
the project's existing Git worktree rooted at PATH, which also selects the project
unless --project is given. That folder must be the one the conversation started
in; dure runs resume AGENT_ID names it for a removed Agent. --account selects the
account that owns the conversation, as for dure run. The preview records the plan
and returns an exact Apply command; --confirm-restart starts the Agent and prints
its Agent ID. A running local app lists it, as it does a dure run. A conversation
another session still holds is refused, and that session keeps running. Keep the
Apply command: it is also the retry after an uncertain response.

Switch-account previews by default; --confirm-restart executes the same backend
transition as the UI account selector. It preserves the exact conversation and
Chat/Terminal mode for Claude, Codex and Antigravity, on local and SSH backends, without an app.
A full window counts until it resets. The command names the limit and its reset
before switching. Add --anyway to proceed.
Claude's general limits alone never block a switch because extra usage may cover them.
The check skips --when-idle waits from outside the session.
A stopped agent switches immediately and is checked even with --when-idle.
A switch scheduled from inside the agent's own session is checked too.
Antigravity finds a conversation by its account's folder, so the first switch that
keeps one makes an account share its conversations with the others. The preview
names what changes and where the old folders stay; applying it also needs
--share-conversations, which --confirm-restart never stands for. That is for a
person to give: inside an agent's session it is refused, also for resume.
A closed, stopped Agent restarts with the selected account and its retained conversation.
The preview's source is running or stopped. A running Agent's provider process
restarts: it loses background work it started (shells, subagents or workflows), and
a script among it may run on by itself, so let that work finish before you apply. Cron jobs and
wakeups it scheduled do not hold a Terminal switch: the resumed conversation is
told the jobs' ids and schedules, and to create again only what is missing.
Choosing the current login keeps the session running. If another switch is pending,
use the preview's Apply command to cancel that switch without restarting the Agent.
Resume a stopped provider with resume --confirm-restart.
If a local Terminal provider exits as it starts on the new account, --confirm-restart
restarts that conversation once through the same recovery as resume --confirm-restart.
If the provider does not start on the new account and the switch reports
agent_runtime_repair_required, resume restarts it on its previous account.
A Terminal switch to an account no agent has run on through Dure yet carries
accountAgentRan false and says that the new session may open on a one-time
provider notice: read it with dure read before sending. A send waits while the
notice is open, and the Agent shows input_required until someone answers it.
A switch to a registered account the recovery list leaves out, while recovery
switches accounts, carries recoveryListed false and says that recovery keeps
the Agent there at its limit unless recovery was turned on for it (recovery on).
ACCOUNT is a registered account's name or ID; dure recovery get PROVIDER on
the same --backend lists both with usage. --account default selects provider defaults.
First register the account on that backend. In the desktop app, use
Settings → Agents. Busy work is retained, never interrupted or silently resent.
A busy refusal names its reason (a running turn, background work, a pending
approval or unsent input) and changes nothing; retry the same command when idle.
A session the backend could not stop safely is kept as it was, and the refusal
(agent_runtime_source_retained) names why when the backend can say; that
changes nothing either.
For Claude it also lists the background work still running in the session.
--when-idle waits instead: the Agent's backend keeps the switch and makes it as
soon as the session is idle, for up to --timeout SECONDS (default 86400), and the
command waits for that. If a terminal session exits meanwhile, the Agent starts
again on the new account, unless it was stopped or removed in Dure. Nothing else
changes while it waits, and the app shows the switch as waiting. The backend decides when the session is idle, as for any switch,
so it waits only for work the session reports. Stderr names what it waits on (JSON
lines with --json), and again when that differs ten minutes later. Background work
that still holds the switch then is named with the command that goes on without
it: --without-background-work and its IDs. That restarts the session once on its
old account, and the switch follows. The session loses the named work and any wakeup
it set. The notice also names the processes that session started, by ID and
program, and its command lists them after --stop-processes with their start times:
once the old session has ended, Dure stops those and no other, unless another
process has the ID by then. Without that list a script may run on by itself, as may
one the notice didn't name. It restarts nothing while the
provider's records name other work, and still waits for a running turn, an open
question or unsent text. A change made meanwhile that keeps the switch, such as a model
picked in the app, leaves the command waiting; one that takes the switch out ends
it. Ctrl-C or a closed terminal stops waiting (exit 130) and running out of time
exits 124; both take the switch back, so neither stops or switches anything, then
or later, except the restart --without-background-work already made. Where it can't be taken back the command says that it still waits. Only
a command that is killed outright leaves the switch waiting unsaid: until its
--timeout, or for as long as a change that replaced its own waits. Run from inside
the Agent's own session, --when-idle schedules the switch for when this turn ends
and returns at once (state scheduled), leaving it queued until --timeout or until
taken back. It is refused by a backend too old to keep a switch. An Agent that runs on the account already
is asked once, without waiting. So is one that another switch already holds: if
the answer ends that switch the command waits after all, and if not it says how to
cancel it.
A preview says what already waits for the Agent. Naming the account the Agent runs
on while a switch waits takes that switch back.
After response loss, retry only with the exact runtime switch command it returns.
Automatic account recovery is separate: see dure recovery --help; it is opt-in.

Notify shows, or with a mode sets, which outcomes of a child Run reach the agent that
started it: all (the default: each finished turn, request for input or approval, error,
exit and stop), attention (all of those but finished turns and the stop of a child that
rests with nothing open) or none. A change applies from the child's next reading; an
outcome held back reaches the parent if a later policy covers it while it is still the
child's current one. Only a Run with a parent has a policy.
Recovery shows, or with on or off sets, whether automatic account recovery may move
the Agent to another account. off keeps it on its account, as dure run --no-recovery
does at launch: at its usage limit it stays there, waiting for the limit to reset when
the provider's recovery policy continues after a reset, and dure recovery status says it
is held there. An Agent on a registered account the recovery list leaves out is
held the same way until on lets recovery move it. It applies from the Agent's next
limit, and off also to a recovery that has not moved the Agent yet. A recovery
group is a boundary first: an account named in any group shares agents only
with accounts it stands in a group with; accounts in no group move only within
their own organization or between two personal plans; see dure recovery --help.
Keep-awake shows, or with on or off sets, whether the Agent stays awake however long it
is idle, for example because a program it started has to keep running. Without it the
backend's idle rule may stop the Agent; its conversation is kept and a message wakes it
(dure runtime --help). It starts nothing: an Agent that rests already goes on resting.
An ephemeral Agent is not removed after its pull requests merge while this is on.
Response prints an Agent's newest finished answer in full: a terminal Agent's from its
provider's history, a chat Agent's from its conversation, also after it stopped. The
Message a parent gets quotes only the answer's first paragraph and names this command.
Lifecycle shows, or with ephemeral or persistent sets, whether the backend removes the
Agent automatically once all of its observed PRs merge and it is idle past the grace
period (default 30m). Workspaces, worktrees and conversation history are kept.

Parent puts agents that already exist under another agent of their project, as the
Work view's Move under does, or with --no-parent at the top level, also out from
under the parent their Run recorded; --run-parent puts them back under that parent.
Each side is named as dure run --parent names it, through the app's last Agent
list, or by exact Agent ID. The backend that runs the agents records the choice, so
it works while the app is closed. The Work view shows it once the app lists both
sides; text names each side the app's last Agent list does not hold, with the command
that opens it in a Space, and --json marks it listed: false. A server's agents also
go under an agent of this computer that the app's Agent list holds:
  dure runs parent fix-12 --parent lead --backend SERVER
Only this computer records that, and it only changes where they are listed. Any other
manager on another backend is refused, as is one of the agents or one below them; on
one backend, so is a manager in another project when the app's Agent list names both.
Each Run keeps the parent it was started with, which dure wait --children and child
results follow.`;

export function parseRunsOptions(args) {
  const { values, positionals } = parseArgs({ args, allowPositionals: true, strict: true,
    options: { backend: { type: "string" }, cursor: { type: "string" }, space: { type: "string" }, account: { type: "string" },
      project: { type: "string", short: "p" }, path: { type: "string" }, cwd: { type: "string" },
      conversation: { type: "string" }, provider: { type: "string" }, name: { type: "string" }, worktree: { type: "string" },
      agent: { type: "string" }, "new-agent": { type: "boolean" }, "permission-override": { type: "string" },
      "idempotency-key": { type: "string" }, parent: { type: "string" }, "no-parent": { type: "boolean" },
      "run-parent": { type: "boolean" }, "move-plan": { type: "string" }, "confirm-restart": { type: "boolean" }, "when-idle": { type: "boolean" },
      "without-background-work": { type: "string" }, "stop-processes": { type: "string" },
      "expected-operation-id": { type: "string" }, "expected-revision": { type: "string" },
      "share-conversations": { type: "boolean" }, anyway: { type: "boolean" },
      timeout: { type: "string" }, json: { type: "boolean" } } });
  if (values.anyway && (positionals[0] !== "switch-account" || values.conversation !== undefined)) {
    throw Object.assign(new Error(RUNS_HELP), { code: "runs_request_invalid" });
  }
  let stay;
  if (values["expected-operation-id"] !== undefined || values["expected-revision"] !== undefined) {
    const operationId = values["expected-operation-id"];
    const journalRevision = Number(values["expected-revision"]);
    if (positionals[0] !== "switch-account" || values.conversation !== undefined || values["confirm-restart"] ||
        !isDureDomainIdV1(operationId) || !Number.isSafeInteger(journalRevision) || journalRevision < 1) {
      throw Object.assign(new Error(RUNS_HELP), { code: "runs_request_invalid" });
    }
    stay = { operationId, journalRevision };
  }
  // Parent takes only its own options, and no other action takes them.
  if (positionals[0] === "parent"
    ? Object.keys(values).some((option) => !PARENT_OPTIONS.has(option))
    : values.parent !== undefined || values["no-parent"] !== undefined || values["run-parent"] !== undefined) {
    throw Object.assign(new Error(RUNS_HELP), { code: "runs_request_invalid" });
  }
  // A conversation resume starts a new Agent, so the project selects where;
  // every other resume keeps its original workspace.
  if (positionals[0] !== "move" && values.conversation === undefined) assertNoConversationProjectOptions({ ...values,
    projectSpecified: Object.hasOwn(values, "project"), pathSpecified: Object.hasOwn(values, "path") });
  if (values.conversation === undefined && (values.agent !== undefined || values["new-agent"])) {
    throw Object.assign(new Error(RUNS_HELP), { code: "runs_request_invalid" });
  }
  return { ...values, stay, newAgent: values["new-agent"], movePlan: values["move-plan"], idempotencyKey: checkedIdempotencyKey(values["idempotency-key"]), rest: positionals,
    noParent: values["no-parent"], runParent: values["run-parent"], whenIdle: values["when-idle"], withoutWork: values["without-background-work"]?.split(","), stopProcesses: values["stop-processes"], shareConversations: values["share-conversations"],
    confirmRestart: values["confirm-restart"], permissionOverride: values["permission-override"], backendSpecified: values.backend !== undefined };
}

const PARENT_OPTIONS = new Set(["parent", "no-parent", "run-parent", "backend", "json"]);

/** The actions that act on an Agent's runtime, each with its refusal of a
 * runtime it cannot act on, also when the backend records none. */
const NO_RUNTIME_CODES = Object.freeze({
  resume: "rehost_native_source_unavailable",
  "switch-account": "account_switch_source_unavailable",
});

// These operations report backend_busy only from admit_request, before
// dispatch. Retry that one request with its original ID, never the switch.
const SWITCH_ADMISSION = new Set(["agent_spawn.list", "agent_runtime.projection.inspect",
  "provider_recovery.get", "agent_runtime.transition"]);

function switchRequest(requestOnce, { pause, signal, now = Date.now }) {
  return (profile, request, options) => {
    if (!SWITCH_ADMISSION.has(request.operation)) return requestOnce(profile, request, options);
    // Admission time comes out of the change's own deadline. A retry
    // must never leave a switch that can apply after the promised wait.
    const { atRest } = request.body;
    const deadline = atRest?.withinMs ? now() + atRest.withinMs : undefined;
    const remaining = () => deadline === undefined ? Infinity : deadline - now();
    return requestPastAdmission(() => requestOnce(profile, deadline === undefined ? request : {
      ...request, body: { ...request.body, atRest: { ...atRest, withinMs: Math.max(1, remaining()) } },
    }, options), { pause, canRetry: (code, ms = 0) => code === "backend_busy" && !signal?.aborted && remaining() > ms });
  };
}

/** Retry the same action with one exact Agent ID. Execution flags are left
 * out so the retry previews first and returns its own exact Apply command. */
function exactRunRetry({ action, agentId, opts, backendId }) {
  return ["runs", action, agentId,
    ...(["notify", "recovery", "keep-awake", "follow-pr", "follow-checks", "lifecycle", "rename"].includes(action) ? opts.rest.slice(2) : []),
    ...(action === "switch-account" ? switchAccountArgs(opts.account, opts.anyway) : []),
    ...(action === "open" ? ["--space", opts.space] : []),
    ...(opts.permissionOverride === undefined ? [] : ["--permission-override", opts.permissionOverride]),
    ...(action === "move" ? ["--project", opts.project] : []),
    "--backend", backendId];
}
// Actions whose optional third word sets a value.
const SWITCH_VALUES = Object.freeze({ notify: CHILD_RESULT_NOTIFY_MODES, recovery: RECOVERY_SWITCHES,
  "keep-awake": KEEP_AWAKE_SWITCHES, "follow-pr": ["on", "off"], "follow-checks": ["on", "off"], lifecycle: AGENT_LIFECYCLE_MODES });
// What a person types to select one Agent or registered account: a name or ID.
const SELECTOR = /^[^\u0000-\u001f\u007f]{1,512}$/u;
/** How long --when-idle waits by default, and at most, in seconds. */
const WHEN_IDLE_MAX_SECONDS = 86_400;
const validWaitSeconds = (value) => /^[1-9][0-9]{0,4}$/.test(value) && Number(value) <= WHEN_IDLE_MAX_SECONDS;

/** Unwraps `backend_transport_remote_error` on a backend refusal so scripts
 * reading `.error.code` get the backend's typed refusal code (for example
 * `agent_runtime_source_busy`) rather than the generic transport wrapper, while
 * keeping `backend_transport_*` for genuine transport failures (#2662). */
function typedRunsError(error) {
  if (!error || error.code !== "backend_transport_remote_error" || typeof error.remoteCode !== "string") {
    return error;
  }
  return { ...error, code: error.remoteCode };
}

function withTypedRunsError(subreport) {
  if (!subreport || subreport.ok || !subreport.error) return subreport;
  return { ...subreport, error: typedRunsError(subreport.error) };
}

export async function collectRunsCommand({
  opts, resolveBackend, resolveAppBackend, resolveTarget, descriptor, command,
  requestBackend: requestOnce = performBackendProfileRequest, run, settle, present = presentAgentRunRuntime,
  presentRuntime = presentAgentRuntime, watch = watchStart, register, loadRegistry = () => ({ state: "absent", agents: [] }), callerBackend,
  currentDirectory = process.cwd, signal, environment = process.env, now, pause,
  errorOutput = (text) => process.stderr.write(`${text}\n`),
}) {
  const [action, selector] = opts.rest;
  const requestBackend = action === "switch-account" ? switchRequest(requestOnce, { pause, signal, now }) : requestOnce;
  const base = { schemaVersion: 1, apiVersion: "dure.runs/v1", action };
  // What was asked, so text can repeat the request for the same Agent.
  const chosenBackend = opts.backendSpecified ? { backendProfileId: opts.backend } : {};
  const asked = { selector, ...chosenBackend };
  const failure = (error, details = {}) => ({ ...base, ok: false, ...details, error: typedRunsError(error) });
  // A resume that started its Agent also says what that start waits on.
  const withStartWait = async (report, { agentId, providerId }, backend) => {
    const startWait = report.ok ? await watch({ agentId, providerId, backend, requestBackend, hmuxCommand: command, now, pause }) : null;
    return startWait ? { ...report, startWait } : report;
  };
  if (opts.conversation !== undefined) {
    return collectConversationResume({ opts, base, withStartWait, chosenBackend, errorOutput, failure, resolveBackend, resolveAppBackend, descriptor,
      requestBackend, register, currentDirectory, loadRegistry, environment, native: { command, run, settle }, wait: { now, pause, signal } });
  }
  if (action === "parent") {
    const selectors = opts.rest.slice(1);
    if (selectors.length === 0 || !selectors.every((value) => SELECTOR.test(value)) ||
        [opts.parent !== undefined, opts.noParent === true, opts.runParent === true].filter(Boolean).length !== 1 ||
        (opts.parent !== undefined && !SELECTOR.test(opts.parent))) {
      return failure({ code: "runs_request_invalid", message: RUNS_HELP });
    }
    let backend;
    try {
      backend = await resolveBackend();
      if (!backend?.profile || backend.error) return failure(backendRequestFailure(backend?.error, backend?.profile));
      return { ...base, ...chosenBackend, ...withTypedRunsError(await collectAgentManagerChoice({ selectors, parent: opts.parent,
        runParent: opts.runParent === true, registry: loadRegistry(), backend, resolveAppBackend, requestBackend })) };
    } catch (error) {
      return failure(backendRequestFailure(error, backend?.profile));
    }
  }
  if (opts.provider !== undefined || opts.name !== undefined || opts.idempotencyKey !== undefined || opts.worktree !== undefined ||
      !["list", "show", "open", "resume", "switch-account", "move", "notify", "recovery", "keep-awake", "follow-pr", "follow-checks", "lifecycle", "response", "rename", "handover", "compact"]
        .includes(action) ||
      (Object.hasOwn(SWITCH_VALUES, action) ? ![2, 3].includes(opts.rest.length) ||
        (opts.rest.length === 3 && !SWITCH_VALUES[action].includes(opts.rest[2]))
        : opts.rest.length !== ({ list: 1, rename: 3 }[action] ?? 2)) ||
      (action === "rename" && !opts.rest[2].trim()) ||
      (action !== "list" && !SELECTOR.test(selector)) ||
      (opts.cursor !== undefined && (action !== "list" || !isDureDomainIdV1(opts.cursor))) ||
      (action === "open" ? !opts.space : opts.space !== undefined) ||
      (opts.confirmRestart && !["resume", "switch-account", "move"].includes(action)) ||
      (opts.permissionOverride !== undefined && (action !== "resume" || !isPermissionOverride(opts.permissionOverride))) ||
      (opts.whenIdle && (action !== "switch-account" || !opts.confirmRestart)) ||
      (opts.shareConversations && (!["resume", "switch-account"].includes(action) || !opts.confirmRestart || !opts.account)) ||
      (opts.timeout !== undefined && (!opts.whenIdle || !validWaitSeconds(opts.timeout))) ||
      (opts.withoutWork && (!opts.whenIdle || !validWorkIds(opts.withoutWork))) ||
      (opts.stopProcesses !== undefined && (!opts.withoutWork || !parseStopProcesses(opts.stopProcesses))) ||
      (action === "move" ? (!SELECTOR.test(opts.project ?? "") || opts.path !== undefined || opts.cwd !== undefined || Boolean(opts.confirmRestart) !== Boolean(opts.movePlan)) : opts.movePlan !== undefined) ||
      (action === "switch-account" ? !SELECTOR.test(opts.account ?? "") : opts.account !== undefined)) {
    return failure({ code: "runs_request_invalid", message: RUNS_HELP });
  }
  const byAgent = opts.shareConversations ? await refuseSharingByAgent({ environment, loadRegistry }) : null;
  if (byAgent) return failure(byAgent);
  let backend;
  try {
    backend = await resolveBackend();
    if (!backend?.profile || backend.error) return failure(backendRequestFailure(backend?.error, backend?.profile));
    const reduce = action === "handover" || action === "compact";
    const operation = "agent_runtime.reduce_context.v1";
    if (reduce && backend.profile.transport.kind !== "local") return failure({
      code: "agent_context_unsupported", message: "This command needs a running Claude agent on this computer.",
    });
    if (reduce) {
      const refused = backendCapabilityUnsupported(backend, operation, "reduce an agent's conversation");
      if (refused) return failure(refused);
    }
    // A project as people type it (project-selector.mjs); the move names its whole ID.
    const project = action === "move" ? await wholeProjectId(opts.project, { backend, requestBackend }) : {};
    if (project.error) return failure(project.error);
    if (action === "move" && opts.movePlan) {
      const projectMove = withTypedRunsError(withSelector(loadRegistry(), await collectAgentProjectMove({ agentId: selector,
        projectId: project.projectId, projectSelector: project.word, movePlan: opts.movePlan, confirmRestart: opts.confirmRestart,
        backend, requestBackend })));
      return { ...base, ok: projectMove.ok, ...asked, projectMove, ...(!projectMove.ok ? { error: projectMove.error } : {}) };
    }
    const registry = loadRegistry();
    if (action === "list") {
      const { page, backend: listedBackend, error } = await listRunRecords({ backend, requestBackend, cursor: opts.cursor });
      return error ? failure(error) : { ...base, ok: true, backend: listedBackend, ...page,
        runs: (await observeRunStatuses(page.runs, { backend, requestBackend, registry }))
          .map((entry) => withSelector(registry, entry)) };
    }
    const found = await resolveRunAgent({ selector, registry, backend, requestBackend, strict: action === "switch-account",
      retry: (agentId) => exactRunRetry({ action, agentId, opts, backendId: backend.profile.id }) });
    // Switch and resume act on the Agent's runtime, read once more where it
    // showed none.
    const resolved = Object.hasOwn(NO_RUNTIME_CODES, action)
      ? await runtimeToActOn({ resolved: found, backend, requestBackend }) : found;
    if (resolved.error) return failure(resolved.error);
    // App-launched, resumed and imported Agents have no spawn receipt; the
    // backend runtime projection still owns their account and recovery.
    const selected = resolved.run ?? resolved.agent;
    const owner = (agent = selected) => ({ ...asked, ...(resolved.run ? { run: agent } : { agent }) });
    // Only an Agent with a Run record gets here without a runtime.
    if (resolved.runtime?.result?.state === "unmanaged") {
      return failure({ code: NO_RUNTIME_CODES[action],
        message: noRuntimeReason({ run: resolved.run, backendId: backend.profile.id }) }, owner());
    }
    if (action === "notify") {
      // Only a Run started by another agent reports to anyone.
      if (!resolved.run) return failure({ code: "run_record_required", message: `${selector} has no Run record. ` +
        "Only a Run started with dure run reports to the agent that started it." }, owner());
      const { policy, error } = await requestChildResultPolicy({ backend, requestBackend,
        operationId: selected.operationId, notify: opts.rest[2] });
      return error ? failure(error, owner()) : { ...base, ok: true, ...owner(), policy };
    }
    if (action === "rename") {
      const called = runReference({ ...base, ...owner() }).name;
      const renamed = await requestAgentRename({ backend, requestBackend, agentId: selected.agentId,
        name: opts.rest[2], called, environment, loadRegistry, callerBackend });
      return renamed.error ? failure(renamed.error, owner()) : { ...base, ok: true,
        ...owner({ ...selected, givenName: renamed.name }), name: renamed.name, changed: renamed.changed, called };
    }
    if (reduce) {
      const { agentId } = selected;
      const { result } = await requestBackend(backend.profile, {
        requestId: randomUUID(), operation, requiredCapabilities: [operation],
        body: { schemaVersion: 1, agentId, action },
      }, backend.transportOptions);
      if (result?.schemaVersion !== 1 || result.agentId !== agentId || result.action !== action ||
          !(action === "handover" ? ["waiting", "writing", "starting", "uncertain"] : ["waiting", "compacting"]).includes(result.state)) {
        return failure({ code: "runs_response_invalid", message: "The backend did not confirm the request." }, owner());
      }
      return { ...base, ...owner(), ok: true, state: result.state };
    }
    if (action === "response") {
      const { answer, error } = await readFinalResponse({ backend, requestBackend, agentId: selected.agentId });
      return error ? failure(error, owner()) : { ...base, ok: true, ...owner(), answer };
    }
    if (action === "recovery") {
      const { pin, error } = await requestRecoveryPin({ backend, requestBackend, agentId: selected.agentId,
        pinned: opts.rest[2] === undefined ? undefined : opts.rest[2] === "off" });
      return error ? failure(error, owner()) : { ...base, ok: true, ...owner(), pin };
    }
    if (action === "follow-pr" || action === "follow-checks") {
      const { followChecks, reviewsSupported, error } = await requestFollowChecks({ backend, requestBackend, agentId: selected.agentId,
        choice: opts.rest[2] });
      if (error) return failure(error, owner());
      return { ...base, ok: true, ...owner({ ...selected, followChecks: { ...selected.followChecks, enabled: followChecks } }), followChecks, reviewsSupported };
    }
    if (action === "keep-awake") {
      const { keepAwake, error } = await requestKeepAwake({ backend, requestBackend, agentId: selected.agentId,
        keepAwake: opts.rest[2] === undefined ? undefined : opts.rest[2] === "on" });
      return error ? failure(error, owner()) : { ...base, ok: true, ...owner(), keepAwake };
    }
    if (action === "lifecycle") {
      const { lifecycle, error } = await requestAgentLifecycle({ backend, requestBackend, agentId: selected.agentId,
        mode: opts.rest[2] });
      return error ? failure(error, owner()) : { ...base, ok: true, ...owner(), lifecycle };
    }
    if (action === "move") {
      const projectMove = withTypedRunsError(await collectAgentProjectMove({ agentId: selected.agentId, projectId: project.projectId,
        projectSelector: project.word, backend, requestBackend }));
      return { ...base, ok: projectMove.ok, ...owner(), projectMove, ...(!projectMove.ok ? { error: projectMove.error } : {}) };
    }
    if (action === "resume") {
      const { permissionOverride } = opts;
      const refused = await cloudResumeRefusal({ run: resolved.run, backend, requestBackend }, resolved.runtime?.result,
        { changesPermission: permissionOverride !== undefined });
      if (refused) return failure(refused, owner());
      const recover = opts.confirmRestart ? collectManagedRehostNamed : collectManagedRehostPreview;
      const recovery = withTypedRunsError(await recover({ opts: { rest: ["rehost", selector], confirmRestart: opts.confirmRestart },
        agentId: selected.agentId, runtime: resolved.runtime, resolveBackend: async () => backend, requestBackend,
        command, run, settle, permissionOverride }));
      const report = { ...base, ok: recovery.ok, ...owner(), recovery,
        ...(recovery.supersededBy && { supersededBy: recovery.supersededBy }), ...(!recovery.ok ? { error: recovery.error } : {}) };
      return opts.confirmRestart && recovery.state !== "unchanged" ? withStartWait(report, selected, backend) : report;
    }
    const app = action === "open" ? (typeof descriptor === "function" ? descriptor() : descriptor) : undefined;
    if (action === "open" && !selected.operationId && !appPresentsAgentRuntime(app)) {
      // An app without the receipt-free contract can only place a Run by its
      // launch receipt; never fall back to launching a provider.
      return failure({ code: "run_record_required", message: `${selected.agentId} has no Run record, and the ` +
        "running Dure app cannot open an Agent without one. Update the app, or open the Agent from the app " +
        "that launched it; show, resume and switch-account work without one." }, owner());
    }
    const launch = action === "show" && resolved.run
      ? await collectRunLaunch({ run: resolved.run, backend, requestBackend }) : {};
    const runtime = resolved.runtime ?? await collectAgentRuntimeCommand({
      args: ["get", selected.agentId], resolveBackend: async () => backend, requestBackend });
    if (!runtime.ok) return failure(runtime.error, owner());
    if (action === "open" && !selected.operationId) {
      const presentation = await presentRuntime({ agent: selected, currentRuntime: runtime.result,
        target: await resolveTarget(opts.space), profile: backend.profile, descriptor: app });
      return { ...base, ok: true, ...owner(), presentation };
    }
    if (action === "switch-account") {
      const accountSwitch = withTypedRunsError(await collectRunAccountSwitch({ run: selected, observation: runtime.result,
        stay: opts.stay, anyway: opts.anyway, environment,
        account: opts.account, confirmRestart: opts.confirmRestart, shareConversations: opts.shareConversations,
        backend, requestBackend, native: { command, run, settle }, whenIdle: opts.whenIdle ? { withoutWork: opts.withoutWork,
          stopProcesses: opts.stopProcesses === undefined ? undefined : parseStopProcesses(opts.stopProcesses),
          timeoutMs: Number(opts.timeout ?? WHEN_IDLE_MAX_SECONDS) * 1000, signal, environment, now, pause,
          resolveBackend: () => resolveBackend({ takesChanges: true }), onWaiting: (event) => errorOutput(opts.json ? JSON.stringify(event)
            : formatAccountSwitchWaiting(event, runReference({ ...base, ...owner() }))),
        } : undefined }));
      return { ...base, ok: accountSwitch.ok, ...owner(), accountSwitch,
        ...(accountSwitch.supersededBy && { supersededBy: accountSwitch.supersededBy }),
        ...(!accountSwitch.ok ? { error: accountSwitch.error } : {}) };
    }
    if (action === "show") {
      const refused = await cloudResumeRefusal({ run: resolved.run, backend, requestBackend }, runtime.result);
      const parent = resolved.run?.parentAgent && withSelector(registry, { agentId: resolved.run.parentAgent.agentId });
      const manager = await collectAgentManager({ agentId: selected.agentId, backend, resolveAppBackend, requestBackend,
        named: (entry) => withSelector(registry, entry) });
      const supersededBy = namedAgent(runtime.result.supersededBy);
      const [turnModel] = supersededBy ? [] : await readTurnModels(backend, [{ agentId: selected.agentId }], { requestBackend }) ?? [];
      return { ...base, ok: true, ...owner(), ...(parent?.selector ? { parentSelector: parent.selector } : {}),
        ...launch, ...manager, ...(selected.followChecks && { reviewsSupported: supportsReviews(backend) }),
        ...await readWaitingMessages(backend, selected.agentId, { requestBackend }),
        ...(supersededBy && { supersededBy }), ...(turnModel && { turnModel }), ...(refused && { resumeRefusal: refused }),
        ...(runtime.continuation && { continuation: runtime.continuation }), runtime: runtime.result };
    }
    const target = await resolveTarget(opts.space);
    const report = await readRunReceipt({ run: selected, backend, requestBackend });
    if (!report.receipt) return failure(report.error ?? { code: "run_receipt_unavailable" }, owner());
    const presentation = await present({ report, currentRuntime: runtime.result, target,
      profile: backend.profile, projectPath: runtime.result.projectionContext?.project?.rootPath,
      descriptor: app });
    return { ...base, ok: true, ...owner(), presentation };
  } catch (error) {
    // The CLI's refusal from loadRegistry or resolveTarget ends the command.
    if (error instanceof CommandExit) throw error;
    return failure(isBackendRequestError(error) || !error?.code
      ? backendRequestFailure(error, backend?.profile)
      : { code: error.code, message: error.message });
  }
}

/** What the Apply of a preview that found no Agent carries as --agent. */
const NO_AGENT = "none";

async function collectConversationResume({ opts, base, withStartWait, chosenBackend, errorOutput, failure, resolveBackend, resolveAppBackend, descriptor,
  requestBackend, register, currentDirectory, loadRegistry, environment, native, wait }) {
  if (opts.rest.length !== 1 || opts.rest[0] !== "resume" || !isDureDomainIdV1(opts.provider) ||
      (opts.project !== undefined && (opts.path !== undefined || !SELECTOR.test(opts.project))) ||
      (opts.path !== undefined && !opts.path) || (opts.account !== undefined && !isDureDomainIdV1(opts.account)) ||
      (opts.worktree !== undefined && (!opts.worktree || opts.path !== undefined)) ||
      opts.cwd !== undefined || opts.space !== undefined || opts.cursor !== undefined || opts.movePlan !== undefined ||
      opts.whenIdle || opts.withoutWork || opts.stopProcesses !== undefined || opts.timeout !== undefined || opts.permissionOverride !== undefined ||
      // Only the Agent that has the conversation moves between accounts.
      (opts.shareConversations && (opts.newAgent || !opts.confirmRestart || opts.account === undefined)) ||
      (opts.agent !== undefined && (opts.newAgent || !isDureDomainIdV1(opts.agent) ||
        (opts.agent !== NO_AGENT && opts.idempotencyKey !== undefined)))) {
    return failure({ code: "runs_request_invalid", message: RUNS_HELP });
  }
  const byAgent = opts.shareConversations ? await refuseSharingByAgent({ environment, loadRegistry }) : null;
  if (byAgent) return failure(byAgent);
  let backend;
  try {
    backend = await resolveBackend();
    if (!backend?.profile || backend.error) return failure(backendRequestFailure(backend?.error, backend?.profile));
    const remote = backend.profile.transport?.kind === "ssh";
    // A project as people type it (project-selector.mjs); both paths below name its whole ID.
    const previewWait = createPreviewWait({ json: opts.json, generatedKey: opts.idempotencyKey === undefined,
      warn: (text) => errorOutput(text.trimEnd()) });
    const project = await wholeProjectId(opts.project, { backend, requestBackend, previewWait });
    if (project.error) return failure(project.error);
    const asked = { conversationId: opts.conversation, providerId: opts.provider };
    const report = (raw) => {
      const conversationResume = withTypedRunsError(raw);
      const made = { ...base, ok: conversationResume.ok, conversationResume,
        ...(!conversationResume.ok ? { error: conversationResume.error } : {}) };
      return conversationResume.execution === "completed" ? withStartWait(made, conversationResume, backend) : made;
    };
    // Every refusal that names Agents prints the command that continues exactly
    // that one, and that leaves it alone if it still runs.
    const candidates = (agentIds) => agentIds.map((agentId) =>
      ({ agentId, retry: conversationAgentArgs({ ...asked, agentId, account: opts.account }) }));
    const refuse = (code, message, agentIds = []) => report({ ...asked, ...chosenBackend, ok: false, state: "refused",
      execution: "refused", candidates: candidates(agentIds), error: { code, message } });
    let holders;
    // An ID no backend would take is refused below, as for a new Agent.
    if (isDureProviderConversationRefV1(opts.conversation)) {
      try {
        // Someone who asks for another Agent only needs to know what runs.
        const scope = { ...asked, backend, requestBackend, native };
        holders = opts.newAgent ? await runningSessions(scope) : await conversationHolders(scope);
      } catch (error) {
        return failure(isBackendRequestError(error) ? backendRequestFailure(error, backend.profile)
          : { code: error.code, message: error.message });
      }
    }
    // The Apply of a preview that found none, and any request with a retry key,
    // is for one new Agent. It starts only while no other Agent has the
    // conversation, so a retry never continues or starts something else.
    const oneNewAgent = Boolean(opts.newAgent) ||
      Boolean(holders) && (opts.agent === NO_AGENT || opts.idempotencyKey !== undefined);
    // An older backend can't say who has it, but the app's Agent list may.
    const listed = holders !== null ? [] : loadRegistry().agents.filter((agent) =>
      agent.conversationId === opts.conversation && agent.provider === opts.provider).map((agent) => agent.id);
    let holder;
    let claimed = false;
    if (opts.agent !== undefined && !oneNewAgent) {
      if (!holders && !listed.includes(opts.agent)) return refuse("conversation_agent_changed", "This backend can't say " +
        "which Agent has this conversation. Nothing was started. Preview again.");
      // Naming an Agent chooses among several, and says whose conversation it
      // is when nothing else can.
      claimed = Boolean(holders) && !holders.agents.includes(opts.agent);
      if (claimed && (holders.agents.length > 0 || !await holders.mayBe(opts.agent))) {
        return refuse("conversation_agent_changed", `${opts.agent} doesn't have this conversation any more. Nothing was ` +
          "started. Preview again.", holders.agents);
      }
      holder = opts.agent;
    } else if (holders && !oneNewAgent) {
      if (holders.agents.length > 1 || !holders.complete) {
        return refuse("conversation_agents_ambiguous", "Several Agents have this conversation, so none was chosen and " +
          "nothing was started. Continue one of them, or add --new-agent.", holders.agents);
      }
      [holder] = holders.agents;
    }
    // Local paths resolve from here; an SSH backend resolves its own absolute paths.
    const folder = (path) => path === undefined || remote ? path : resolvePath(currentDirectory(), path);
    if (holder) {
      return report(await collectConversationAgentResume({ ...asked, ...chosenBackend, retry: opts.agent !== undefined, claimed,
        agent: withSelector(loadRegistry(), { agentId: holder }),
        recorded: !holders || holders.recorded.includes(holder),
        runningElsewhere: (holders?.running ?? []).filter(({ agentIds }) => !agentIds.includes(holder)),
        asked: { name: opts.name, projectId: project.projectId, projectPath: folder(opts.path), worktreePath: folder(opts.worktree), remote },
        account: opts.account, confirmRestart: opts.confirmRestart, shareConversations: opts.shareConversations,
        backend, requestBackend, native, wait }));
    }
    if (opts.project === undefined && opts.path === undefined && opts.worktree === undefined && remote) {
      return failure({ code: "runs_request_invalid",
        message: "Select the project on this SSH backend with --project and its name or ID, an absolute --path or an absolute --worktree." });
    }
    const worktreePath = folder(opts.worktree);
    const projectPath = opts.project !== undefined ? undefined : worktreePath ?? folder(opts.path ?? ".");
    const agentLookup = opts.newAgent ? "not_asked" : holders === null ? "unsupported" : "none";
    // Said on stderr too, as a script reads no preview.
    const notice = newAgentNotice({ agentLookup, hmuxAnswered: holders?.hmuxAnswered ?? true });
    if (notice) errorOutput(notice);
    return report(await collectRunConversationResume({
      ...asked, ...chosenBackend, previewWait, agentLookup, notice, running: holders?.running ?? [],
      heldBy: opts.newAgent ? [] : candidates(holders?.agents ?? listed),
      mayHaveIt: !opts.newAgent && holders ? async (place) => {
        const { here, others } = await holders.mayHaveIt(place);
        return { here: candidates(here), others };
      } : undefined,
      // A writer that appears after the lookup above refuses the start late.
      // Asked once more, the one Agent bound to the only session here that runs
      // the conversation now is named (#2883).
      runsItNow: !opts.newAgent && holders ? (except) =>
        agentRunningConversation({ ...asked, backend, requestBackend, native, except }) : undefined,
      earlierAgents: opts.newAgent ? (except) => earlierHolders({ ...asked, backend, requestBackend, native, except }) : undefined,
      projectId: project.projectId, projectPath, worktreePath,
      agentName: opts.name, account: opts.account, idempotencyKey: opts.idempotencyKey,
      confirmRestart: opts.confirmRestart, backend, resolveAppBackend, requestBackend, register,
      descriptor: typeof descriptor === "function" ? descriptor() : descriptor,
    }));
  } catch (error) {
    return failure(isBackendRequestError(error) || !error?.code
      ? backendRequestFailure(error, backend?.profile)
      : { code: error.code, message: error.message });
  }
}

/** A --when-idle wait that ended before the backend answered exits as dure wait does. */
const WAIT_EXIT_CODES = Object.freeze({ timed_out: 124, interrupted: 130 });

/** Resume, and an account switch that restarts its exited target, is
 * finished only after native execution and binding publication. */
export function runsCommandExitCode(report) {
  const { accountSwitch, recovery, projectMove } = report.conversationResume ?? report;
  return (!report.ok && WAIT_EXIT_CODES[accountSwitch?.waited?.outcome]) ||
    managedRecoveryExitCode({ ok: report.ok, state: (accountSwitch ?? recovery ?? projectMove)?.state }, 2);
}

/** A listed Run's name, with the handle that selects it beside a given name.
 * The app's own list shows the same given name, which is no handle. */
const listedName = ({ givenName, selector, name }) => givenName === undefined ? selector ?? name
  : `${givenName} (${selector && selector !== givenName ? selector : name})`;

export function formatRunsCommand(report, nowMs = Date.now()) {
  const { backendProfileId } = report.conversationResume ?? report;
  return [runsReportText(report, nowMs), ...startWaitLines(report.startWait, backendProfileId)].join("\n");
}

function runsReportText(report, nowMs) {
  const timeout = previewTimeoutText(report.error);
  if (timeout) return timeout;
  if (report.conversationResume) return report.conversationResume.keepsAgent
    ? formatConversationAgentResume(report.conversationResume) : formatRunConversationResume(report.conversationResume);
  const reference = runReference(report);
  if (report.supersededBy && !report.ok) return withAgentId([
    `${reference.name}: ${report.error.message}`, openHolder(report.supersededBy, reference),
  ], reference).join("\n");
  if (report.projectMove) return formatAgentProjectMove(report.projectMove, reference);
  if (report.accountSwitch) return formatRunAccountSwitch(report.accountSwitch, reference);
  if (!report.ok) return withAgentId([
    `${report.error.remoteCode ?? report.error.code}: ${namedMessage(report.error.message ?? "Run request failed", reference)}`,
    ...formatRunCandidates(report.error.candidates, { short: true }),
    ...(report.recovery?.continuation ? formatRunRecovery(report.recovery, reference) : []),
  ], reference).join("\n");
  if (report.action === "list") return [
    "NAME\tPROVIDER\tRECOVERY\tLIVE\tLAUNCH STATE (not liveness)\tPULL REQUEST",
    ...report.runs.map((entry) =>
      `${listedName(entry)}\t${entry.providerId}\t${entry.recovery ?? "unknown"}\t${livenessCell(entry, nowMs)}\t${entry.launchState}\t${pullRequestCell(entry)}`),
    ...report.runs.flatMap((entry) => (!entry.settlement || ["launch_failed", "unobservable"].includes(entry.settlement.state)) && ["let_go", "unknown"].includes(entry.firstPrompt?.state)
      ? firstPromptLines(entry.firstPrompt, { name: listedName(entry), selector: entry.agentId, backendId: report.backendProfileId }) : []),
    ...pullRequestObservationLines(report.pullRequestObservation, nowMs),
    ...(report.nextCursor ? [`Next cursor: ${report.nextCursor}`] : []),
  ].join("\n");
  if (report.action === "resume") return formatRunRecovery(report.recovery, reference).join("\n");
  if (report.action === "notify") return formatChildResultPolicy(report.policy, reference.name);
  if (report.action === "recovery") return formatRecoveryPin(report.pin, reference.name);
  if (report.action === "follow-pr" || report.action === "follow-checks") return formatFollowChecks(report, reference.name);
  if (report.action === "handover" && report.state === "uncertain")
    return "The new conversation started, but its handover may not have arrived. Open the agent in Dure to send it again or to dismiss it.";
  if (report.action === "handover" && report.state === "starting")
    return "The new conversation is starting. If it asks a question in its terminal, answer it there.";
  if (report.action === "handover" || report.action === "compact") return report.state === "waiting"
    ? "Starts when the agent finishes its current work."
    : report.action === "handover" ? "Writing a handover…" : "Compacting";
  if (report.action === "keep-awake") return formatKeepAwake(report.keepAwake, reference.name);
  if (report.action === "lifecycle") return formatAgentLifecycle(report.lifecycle, reference.name);
  if (report.action === "parent") return formatAgentManagerChoice(report);
  if (report.action === "response") return formatFinalResponse(report.answer, reference);
  if (report.action === "rename") return withAgentId([formatAgentRename(report)], reference).join("\n");
  if (report.action === "open") {
    return `${reference.name}: ${report.presentation.state} ${report.presentation.pane?.spaceId}/${report.presentation.pane?.panelId}`;
  }
  return formatRun(report, reference, nowMs).join("\n");
}

/** The LIVE column: a Run that rests says for how long. */
const livenessCell = ({ liveness, restingSinceMs }, nowMs) =>
  liveness === "resting" ? restingFor(restingSinceMs, nowMs) : liveness ?? "unknown";

const openHolder = (holder, { backendId }) =>
  `Open: ${runCommandLine({ selector: holder.agentId, backendId }, "open")} --space <space-id>`;

function formatRun(report, reference, nowMs) {
  const { run, runtime, parentSelector, manager } = report;
  const source = runtime.receipt?.authority?.authority;
  // Sessions and workspaces are taken by their short IDs (short-id.mjs); the
  // Agent's ID is shown as its reference says, and the operation whole, as
  // --operation-id takes it.
  const show = shortIds([reference.agentId, source?.binding.sessionId, source?.runtimeWorkspaceId,
    run?.parent?.sessionId, run?.parent?.workspaceId, manager?.sessionId, manager?.workspaceId]
    .filter((id) => id !== undefined));
  // Open, switch-account and resume act on the recorded runtime and are refused
  // without one. Its provider may still run, when only recording it failed.
  const hasRuntime = runtime.state !== "unmanaged";
  const applying = runtime.pendingNativeRehost?.state === "applying";
  return withAgentId([
    ...(report.supersededBy ? [`${reference.name}: ${supersededMessage(report.supersededBy)}`] : hasRuntime ? [
      `${reference.name}: ${applying ? "applying" : runtimeStateLabel(runtime)} runtime selection`,
      "Selection is durable metadata, not current process liveness.",
    ] : [`${reference.name}: no runtime recorded on its backend, which open, switch-account and resume need`]),
    ...formatRunLaunch(report, reference),
    ...formatLastStart(runtime, nowMs), ...formatWaitingMessages(report.waitingMessages),
    ...formatTurnModel(report.turnModel, nowMs),
    ...(source ? [`Session: ${show(source.binding.sessionId)}`, `Workspace: ${show(source.runtimeWorkspaceId)}`] : []),
    ...(run ? [
      `Operation: ${run.operationId}`,
      ...formatRunLifecycleLine(run),
      ...pullRequestLines(run, nowMs),
      ...followChecksLine(run, report.reviewsSupported),
      ...(run.parentAgent ? [`Parent agent: ${parentSelector ?? "not in the app's Agent list"}`] : []),
      ...(run.parent ? [`Parent session: ${show(run.parent.sessionId)} --workspace ${show(run.parent.workspaceId)}`] : []),
      ...(run.sendDelivery ? [`Send delivery: ${run.sendDelivery} (dure send uses only its durable inbox)`] : []),
    ] : ["No Run record: launched, resumed or imported by the app."]),
    ...formatAgentManager(report, show),
    ...(report.supersededBy ? [openHolder(report.supersededBy, reference)] : hasRuntime ? [
      `Open: ${runCommandLine(reference, "open")} --space <space-id>`,
      ...nativeRehostLines(runtime.pendingNativeRehost, report.continuation),
      ...(report.resumeRefusal ? [report.resumeRefusal.message] : [
        `Switch account: ${runCommandLine(reference, "switch-account")} --account <account>`,
        ...(applying ? [] : [`Recover: ${runCommandLine(reference, "resume")}`]),
      ]),
    ] : []),
  ], reference);
}
