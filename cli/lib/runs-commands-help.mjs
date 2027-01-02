// Each form belongs to one action. A paragraph shared by several actions
// appears once in the whole help and once under each of them.
import { MAX_AGENT_NAME_CHARS } from "./agent-name.mjs";
import { FOLLOW_PR_HELP } from "./run-pull-requests.mjs";

const follow = ["follow-pr", "follow-checks"];
const form = (name, args, ...more) => ({ name, usage: [`dure runs ${name} ${args}`, ...more] });

const byAgent = ["show", "scope", "open", "resume", "move", "switch-account", "rename", "recovery",
  ...follow, "keep-awake", "lifecycle", "response", "compact", "handover", "review"];

export const RUNS_COMMANDS = Object.freeze({
  command: "dure runs",
  footer: "dure runs --help has the rest.",
  rows: [
    form("list", "[--cursor CURSOR] [--backend ID] [--json]"),
    form("show", "<agent> [--backend ID] [--redact [--project ID] | --json]"),
    form("scope", "[show] [<agent>] [--revision N] [--backend ID] [--json]"),
    form("scope", "history [<agent>] [--before-revision N] [--limit N] [--backend ID] [--json]"),
    form("scope", "set <agent> (--file PATH | --objective TEXT | ...edit flags)",
      "                  [--note TEXT] [--expected-revision N] [--idempotency-key KEY] [--backend ID] [--json]"),
    form("rename", "<agent> NAME [--backend ID] [--json]"),
    form("open", "<agent> --space ID|NAME [--backend ID] [--json]"),
    form("resume", "<agent> [--permission-override require_approvals|auto_edit|bypass_approvals]",
      "                 [--confirm-restart] [--backend ID] [--json]"),
    form("resume", "--conversation ID --provider ID [--agent AGENT_ID] [--account ACCOUNT_ID|default]",
      "                 [--confirm-restart [--share-conversations]] [--backend ID] [--json]"),
    form("resume", "--conversation ID --provider ID --new-agent [--project PROJECT | --path PATH]",
      "                 [--worktree PATH] [--name NAME] [--account ACCOUNT_ID|default]",
      "                 [--idempotency-key KEY] [--confirm-restart] [--backend ID] [--json]"),
    form("move", "<agent> --project PROJECT [--backend ID] [--json]"),
    form("move", "<agent-id> --project PROJECT --move-plan PLAN --confirm-restart [--backend ID] [--json]"),
    form("switch-account", "<agent> --account ACCOUNT|default [--anyway]",
      "                         [--confirm-restart [--share-conversations] [--when-idle [--timeout SECONDS]",
      "                         [--without-background-work ID[,ID...]",
      "                          [--stop-processes PID:START[,PID:START...]]]]] [--backend ID] [--json]"),
    form("switch-account", "<agent> --account ACCOUNT|default",
      "                         --expected-operation-id ID --expected-revision REVISION [--backend ID] [--json]"),
    form("notify", "<agent> [all|attention|none | --batch DUR|off] [--backend ID] [--json]"),
    form("recovery", "<agent> [on|off] [--backend ID] [--json]"),
    form("review", "AGENT NUMBER --reader READER [--backend ID] [--json]"),
    form("answer", "ID yes [--backend ID] [--json]"),
    form("answer", "ID not-yet \"REASON\" [--backend ID] [--json]"),
    ...follow.map(name => form(name, "<agent> [on|off] [--backend ID] [--json]")),
    form("handover", "<agent> [--backend ID] [--json]"),
    form("compact", "<agent> [--backend ID] [--json]"),
    form("keep-awake", "<agent> [on|off] [--backend ID] [--json]"),
    form("lifecycle", "<agent> [ephemeral|persistent] [--backend ID] [--json]"),
    form("response", "<agent> [--backend ID] [--json]"),
    form("parent", "<agent-id|name|session-id>... (--parent AGENT | --no-parent | --run-parent)",
      "                 [--backend ID] [--json]"),
    form("queue", "[list] [--backend ID] [--json]"),
    form("queue", "start <queue-id> [--backend ID] [--json]"),
    form("queue", "up <queue-id> [--first] [--backend ID] [--json]"),
    form("queue", "remove <queue-id> [--backend ID] [--json]"),
    form("queue", "limit [auto | N] [--backend ID] [--json]"),
  ],
  notes: [
    { text: `Text names the agent and gives its ID once. --json keeps exact IDs and commands.` },
    { about: [...byAgent, "notify"], text: `<agent> takes a name, project/name, Agent ID, Session ID or Run operation ID.
If names repeat across projects, use project/name. Dure checks the app's Agent
list first, then earlier Runs if none match. On a tie it refuses and gives a
command per match. A launch that got no runtime (failed, retry_required)
doesn't count. The backend resolves Session IDs even after the app loses panes.
dure ls --alive lists live Session IDs.` },
    { about: byAgent, text: `App launches, resumes and imports lack Run records. These actions
can select these agents with backend confirmation.` },
    { about: ["list"], text: `Lists durable Run records, including headless Runs and earlier app/Host generations.
List names any repository the backend cannot ask. It returns up to 64 records.
Pass nextCursor to --cursor on the same backend until nextCursor is null.` },
    { about: ["list"], text: `List shows recovery (on/off) and current liveness (alive/resting/exited);
either is unknown when its backend cannot report it. These are recovery and
liveness in --json. An agent that rests was stopped while idle and keeps its
conversation; LIVE says for how long (restingSinceMs in --json), and a message
starts it again where it can. launchState describes the original launch, not
current process liveness.` },
    { about: ["list", "show"], text: `List and show include pull requests on the Run's branch or one the agent
claimed (opened, closed, reopened or merged). They show checks while the pull
request is open. In --json, pullRequests[].source says "run" or "claim" when
the backend reports it. The pullRequests field in --json keeps the last known
checks even after a close or merge. List and show report what became of a held
first prompt (firstPrompt in JSON). They print the name a person or agent gave
(givenName in --json).` },
    { about: ["show"], text: `Show reads the current runtime selection and, when set, summarizes the Run's
scope card (scope in --json). If the backend keeps manager links,
it shows the manager a person chose or, by default, the parent the Run recorded
(managerLink and manager in --json). It says when the agent was last started
and what started it, where its backend records that
(runtime.projectionContext.lastStart in --json). For Claude and Codex it names
the model and effort the agent's latest turn ran on, as the provider recorded
them, and warns when that is not the model the agent is set to (turnModel in
--json: latestTurn, selected, and differs for the warning).
When the Host is gone and another agent runs the conversation, show names that
agent instead of a turn on the superseded Run (supersededBy in --json).
It counts messages that wait behind a handover or may not have arrived (waitingMessages in
--json).` },
    { about: ["show"], text: `For a Run that did not launch, show gives the launch state, stage and error.
It says when folder trust awaits a person (launch in --json). It prints open,
switch-account and resume commands only for agents with a recorded runtime.
All three require one.` },
    { about: ["show", "resume", "switch-account"], text: `For a missing runtime, resume and switch-account recheck, then proceed or
report launch progress.` },
    { about: ["show"], text: `For live Session observations use dure ls. Use the Session/workspace from show
with dure read <session-id> --workspace ID or dure send <session-id> --workspace ID.` },
    { about: ["scope"], text: `Scope reads or updates a Run's versioned scope card: its objective, what it may
decide, what it must not do, owner's words as recorded on this card, and its
full revision history. It works for both terminal Runs and Chat agents on macOS
and Linux and stays with the Agent across restarts, stops and handovers. A scope
card is no approval for money, limits, credentials, or wider permissions.` },
    { about: ["scope"], text: `Show and history are readable by the owner, the agent itself (omit <agent>
inside an agent's own session or Chat tool shell), and any peer agent. Pass
--revision N to show an earlier revision. History lists revisions newest-first
with --before-revision N and --limit N (1 to 100), and may end a page early to
stay within the response size limit.` },
    { about: ["scope"], text: `Only a local owner on the backend's computer can edit a scope card with set;
calls over SSH, from an agent's session, Chat tool shell or MCP are refused with
agent_scope_owner_only. Pass --file PATH (or - for stdin) with a JSON card, or
combine flags: --objective TEXT, --may-decide / --add-may-decide /
--remove-may-decide / --clear-may-decide, --must-not-do / --add-must-not-do /
--remove-must-not-do / --clear-must-not-do, --quote / --add-quote /
--remove-quote / --clear-quotes (with optional --quote-context TEXT for one
quote), and --note TEXT for the revision history. Unmentioned fields carry
forward from the current revision; --expected-revision guards against concurrent
edits, and --idempotency-key requires --expected-revision (without --add-* or
--remove-* flags).` },
    { about: ["rename"], text: `Rename gives the Agent a name in plain words, such as "Phone messages": any
language, one line cut at ${MAX_AGENT_NAME_CHARS} characters. The backend keeps
it (givenName in --json). Its worktree, branch, ID and the handle its Run
started with (name) stay as they were and still select it. Only a person
changes a name a person gave; from an agent's own shell, here or for a server's
agent, the rename is that agent's. The app shows the same name, and one given
there is the backend's too.` },
    { about: ["open"], text: `Open attaches the existing runtime. It never launches a provider. Without a Run
record it needs a Terminal Agent and an app that supports it. It can reattach
a live Session after the app loses its panes. Use open after recovery to place
the pane. --space takes a Space ID or name. dure spaces list prints both.` },
    { about: ["show", "move", "resume"], text: `-p PROJECT is short for --project PROJECT.` },
    { about: ["move", "resume"], text: `Use runs move for an idle or stopped Claude or Codex conversation on the same
backend.` },
    { about: ["move"], text: `Move previews first and returns an exact Apply command requiring
--confirm-restart. Live sources require the exact observed idle revision and
output position. New activity invalidates the preview. Claude Terminal moves
require CLI 2.1.223 or later and unambiguous exact history. Original checkout
claims are retained. Chat and Terminal moves preserve their mode. Unobservable
sources remain unsupported. No project files are copied or deleted. The
selected backend owns both projects.` },
    { about: ["resume"], text: `Resume previews exact local recovery. --confirm-restart executes and publishes.
An agent keeps its folder and project, refusing --project, --path and --cwd.
A Run record cannot replace conversation or native recovery data lost on reboot.` },
    { about: ["resume"], text: `Recovery keeps the conversation without an open app. Claude and Codex terminals
keep the last recorded turn's model and effort. Confirmed stopped sources
awaiting a deferred target (hibernated terminal or Chat) use backend wake.
Running terminals restart between turns. A busy one is refused and nothing
waits. The app's Restart now stops its step. Older backends restart
immediately. Ended native sources use native rehost. Closed, stopped agents use
the app's backend transition. Chat's backend recover safely repeats,
relaunching only ended providers. If a change such as an account switch failed
to start one (repair_required), the app's repair restores the prior state. Over
SSH, wake, restart, repair and Chat recover run here. Native rehost runs on the
backend host.` },
    { about: ["resume"], text: `As in the app, a person chooses --permission-override. Running or stopped
agents restart in that mode, keeping conversation, account, model and effort. A
busy agent is refused and nothing stops. Cloud agents and those running in that
mode stay as they are.` },
    { about: ["resume"], text: `After an uncertain response use only the exact status/retry commands returned.
Never repeat a name-based resume. Wake retains operation ID, journal revision
and request key and publishes through the backend. Publish separately only when
native rehost returns that command. Native rehost waits up to a minute for
Hmux. Only rehost and publication of its binding together give ok true and exit
0. While Hmux applies it, expect ok false, state running and exit 75 with
finish/status/publish commands. Until then leave the agent alone. Repeat finish
until exit 0. It waits on that operation and publishes once, never starting
another. If Hmux holds a restart for this source, resume previews and continues
it.` },
    { about: ["resume"], text: `After starting Claude, resume watches startup for a few seconds, at most 45.
If Claude waits for a person, resume succeeded. Do not repeat it. Text explains
the wait and how to show it to them. startWait.on in --json is login, code_mode,
approval or terminal (something else).` },
    { about: ["resume", "switch-account"], text: `While the backend finishes a restart or switch (e.g. stopping the old session),
state waiting and exit 75 mean use the returned status command. Do not resend.` },
    { about: ["resume"], text: `Resume --conversation ID names a conversation. --provider names its owner. It
reuses the agent the backend recorded or whose session here runs or last ran
that conversation. A session that still runs is refused and left running. To
change its account use switch-account, and don't stop the agent first. Ended
sessions restart on the same agent, keeping manager, children, inbox, goal,
name and account unless --account selects another login. Multiple matches block
restart. Choose with --agent from the commands listed. Preview names the agent.
Apply refuses if the match changed (--agent ID or --agent none for no match).
Retry that Apply after an uncertain response.` },
    { about: ["resume"], text: `No match or --new-agent starts a new agent. After dure remove, an in-place
restart is impossible. dure runs resume AGENT_ID gives the conversation and
original folder. If a possible match ended there without a recorded
conversation (e.g. on reboot), Dure names it and requires --agent to confirm or
--new-agent. A backend unable to check starts a new agent and warns in preview
and stderr. While an agent has the conversation, --name or a different
--project, --path or --worktree needs --new-agent. The receipt gives dure stop
AGENT for the earlier agent (continuation.stopEarlier in --json). If
Dure's records name an Agent of another project for that conversation,
continuing it into a project with a wider allowed account set is refused; where
no record names the conversation, the start may go on. Like
rename, --name takes plain words in any language.` },
    { about: ["resume"], text: `New terminal agents start in the registered project root (--project, --path
or current directory) or its existing Git worktree at --worktree PATH, which
selects the project unless --project is given. Use the original folder and
owning --account as for dure run. A Claude conversation that started in a
subfolder of the checkout resumes there while it exists. A session holding the conversation blocks
a start and keeps running. Preview records the plan. Its exact Apply with
--confirm-restart starts the agent and prints its ID. A running local app
lists it as for dure run.` },
    { about: ["resume", "switch-account"], text: `Antigravity uses account folders. The first switch keeping a conversation
shares that account's conversations with the others. Preview shows what changes
and where the old folders stay.
Only a person outside an agent session can consent. Add --share-conversations
to --confirm-restart, also for resume.` },
    { about: ["switch-account"], text: `Switch-account previews by default. --confirm-restart applies the same switch
as the app's account selector.
Claude, Codex and Antigravity keep conversation and Chat or Terminal mode
locally and over SSH, even with the app closed.` },
    { about: ["switch-account"], text: `Use a registered name or ID. dure recovery get PROVIDER on the same --backend
lists both with usage. --account default uses provider defaults. Register on
that backend first in Settings → Agents. Busy work is retained, never
interrupted or silently resent.` },
    { about: ["switch-account"], text: `A full window counts until it resets. The command names the limit and its reset
before switching. Add --anyway to proceed. Claude's general limits alone never
block a switch because extra usage may cover them. The check skips --when-idle
waits from outside the session. A stopped agent switches immediately and is
checked even with --when-idle. A switch scheduled from inside the agent's own
session is checked too.` },
    { about: ["switch-account"], text: `Preview shows pending switches and whether the source runs or is stopped.
Closed, stopped agents restart on the chosen account. Running providers
restart, losing background work (shells, subagents, workflows). Scripts may
continue. Let work finish first. Cron jobs and wakeups never hold a Terminal
switch. The conversation gets job IDs and schedules to recreate only missing jobs.
Choosing the current login keeps the session. Apply it to cancel a pending
switch without restarting.` },
    { about: ["switch-account"], text: `Use resume --confirm-restart for a stopped provider. If a local Terminal
provider exits on startup on the new account, a confirmed switch tries that
recovery once. On agent_runtime_repair_required, resume restores the previous
account.` },
    { about: ["switch-account"], text: `accountAgentRan false means no agent used that Terminal account through Dure.
Check dure read for a one-time notice before sending. Until answered, sends
wait and the agent shows input_required.
recoveryListed false means automatic recovery switches accounts but leaves
that registered account off its list. At its limit the agent stays there unless
you enable recovery for that agent with recovery on.` },
    { about: ["switch-account"], text: `A busy refusal names the running turn, background work, open approval or
unsent input. For Claude it lists background work still running. Retry when
idle. If the backend cannot stop a session safely, agent_runtime_source_retained
gives the reason when known. Neither refusal changes anything.` },
    { about: ["switch-account"], text: `With --when-idle the command waits. The backend queues the switch until idle or
--timeout SECONDS (default 86400). Only work the session reports holds it, as
for any switch. The app shows waiting. Nothing else changes. If the terminal
exits, the agent restarts on the new account unless stopped or removed in Dure.
Stderr says what blocks the switch (JSON lines with --json) and reports any
change ten minutes later. For background work still blocking, it lists the work
and a command with --without-background-work and its IDs. That restarts once on
the old account before switching, losing that work and any wakeup it set. It
restarts nothing while the provider's records name other work. Turns, open
questions and unsent input still hold the switch.` },
    { about: ["switch-account"], text: `The notice names session processes by ID and program. --stop-processes pairs
IDs with start times. After session exit Dure stops only those, skipping
reused IDs. Unlisted scripts may continue, as may all scripts without a list.` },
    { about: ["switch-account"], text: `A change keeping the switch (e.g. an app model choice) keeps the wait.
Removing it ends the wait. Ctrl-C or terminal closure exits 130. Timeout
exits 124. Both withdraw the switch, stopping or switching nothing now or later
except a restart --without-background-work already made. Failed withdrawal
is reported. Only killing the command outright can silently leave it queued
until --timeout or as long as a replacement waits.` },
    { about: ["switch-account"], text: `Inside the session --when-idle schedules for turn end and immediately returns
state scheduled. It stays queued until --timeout or withdrawal. Older backends
unable to queue refuse. An agent on that account already or with a pending
switch is asked once without waiting. If that ends the pending switch the
command waits after all. Otherwise it explains cancellation.
After response loss retry only the exact runtime switch command returned.
Automatic account recovery is separate and opt-in. See dure recovery --help.` },
    { about: ["notify"], text: `Notify shows the inbox batch window. --batch 10m holds other agents’ messages
for one digest (30s to 2h). Only the agent itself or the person can change it.
--batch off wakes it for held messages now. This also works without a parent.
Notify also shows, or with a mode sets, which outcomes of a child Run reach the
agent that started it: all (the default: each finished turn, request for input
or approval, error, exit and stop), attention (all of those but finished turns
and the stop of a child that rests with nothing open) or none. A change applies
from the child's next reading; an outcome held back reaches the parent if a
later policy covers it while it is still the child's current one. Only a Run
with a parent has a policy.` },
    { about: ["recovery"], text: `Recovery shows, or with on or off sets, whether automatic account recovery may
move the Agent to another account. off keeps it on its account, as dure run
--no-recovery does at launch: at its usage limit it stays there, waiting for
the limit to reset when the provider's recovery policy continues after a reset,
and dure recovery status says it is held there. An Agent on a registered
account the recovery list leaves out is held the same way until on lets
recovery move it. It applies from the Agent's next limit, and off also to a
recovery that has not moved the Agent yet. A recovery group is a boundary
first: an account named in any group shares agents only with accounts it stands
in a group with; accounts in no group move only within their own organization
or between two personal plans; see dure recovery --help.` },
    { about: ["keep-awake"], text: `Keep-awake shows, or with on or off sets, whether the Agent stays awake however
long it is idle, for example because a program it started has to keep running.
Without it the backend's idle rule may stop the Agent; its conversation is kept
and a message wakes it (dure runtime --help). It starts nothing: an Agent that
rests already goes on resting. An ephemeral Agent is not removed after its pull
requests merge while this is on.` },
    { about: ["response"], text: `Response prints an Agent's newest finished answer in full: a terminal Agent's
from its provider's history, a chat Agent's from its conversation, also after
it stopped. The Message a parent gets quotes only the answer's first paragraph
and names this command.` },
    { about: ["lifecycle"], text: `Lifecycle shows, or with ephemeral or persistent sets, whether the backend
removes the Agent automatically once all of its observed PRs merge and it is
idle past the grace period (default 30m). Workspaces, worktrees and
conversation history are kept.` },
    { about: [...follow, "show"], text: FOLLOW_PR_HELP },
    { about: follow, text: `Follow-checks is another name for follow-pr.` },
    { about: ["review", "answer"], text: `Review succeeds only for the approved commit and base branch. Only the named
reader can answer or change its answer from its own local Chat or terminal. An
agent using your GitHub login can merge outside Dure.` },
    { about: ["review"], text: `While waiting, use --reader to change readers.` },
    { about: ["answer"], text: `For a reason starting with "-", use -- as in dure runs answer ID not-yet --
"-missing file".` },
    { about: ["handover"], text: `Handover starts fresh from the agent's written handover.` },
    { about: ["compact"], text: `Compact uses a short summary.` },
    { about: ["handover", "compact"], text: `Give a local Claude agent name or ID. The command waits for its current turn to end.` },
    { about: ["parent"], text: `Parent puts agents that already exist under another agent of their project, as the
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
Child waits, results and open questions follow the move. Top level keeps the last
recipient. --run-parent restores the starting parent. No permissions move.` },
    { about: ["queue"], text: `Queue lists work waiting in line on the selected backend, in order, with one
line saying why each waits (computer room, login usage limit and reset time, or
a removed account, model or permission). Start launches an item now when it
waits only on computer room; up moves it up one spot (or --first to the front);
remove takes it out; limit inspects or sets how many agents work at once
(1-32, or auto for the computer's default).` },
  ],
});
