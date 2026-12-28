import { MAX_AGENT_NAME_CHARS } from "./agent-name.mjs";
import { FOLLOW_PR_HELP } from "./run-pull-requests.mjs";
import { REVIEW_HELP, REVIEW_USAGE } from "./run-review.mjs";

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
${REVIEW_USAGE}
  dure runs follow-pr <agent> [on|off] [--backend ID] [--json]  (also follow-checks)
  dure runs handover <agent> [--backend ID] [--json]   Start fresh from the agent's written handover
  dure runs compact <agent> [--backend ID] [--json]    Compact with a short summary
  Both take a local Claude agent name or ID and wait for its current turn to end.
  dure runs keep-awake <agent> [on|off] [--backend ID] [--json]
  dure runs lifecycle <agent> [ephemeral|persistent] [--backend ID] [--json]
  dure runs response <agent> [--backend ID] [--json]
  dure runs parent <agent-id|name|session-id>... (--parent AGENT | --no-parent | --run-parent)
                   [--backend ID] [--json]
  dure runs queue [list] [--backend ID] [--json]
  dure runs queue start <queue-id> [--backend ID] [--json]
  dure runs queue up <queue-id> [--first] [--backend ID] [--json]
  dure runs queue remove <queue-id> [--backend ID] [--json]
  dure runs queue limit [auto | N] [--backend ID] [--json]

<agent> is an Agent's name, project/name when two projects use that name, Agent ID,
Session ID or Run operation ID. An Agent in the app's Agent list comes before earlier
Runs of the same name. Text names the Agent and gives its ID once; --json keeps exact
IDs and commands.

Rename gives the Agent a name in plain words, such as "Phone messages": any language,
one line of up to ${MAX_AGENT_NAME_CHARS} characters, cut there. Its backend keeps it, and list and show print it
(givenName in --json). Its worktree, branch, ID and the handle its Run started with
(name) stay as they were and still select it. Only a person changes a name a person
gave; from an agent's own shell, here or for a server's agent, the rename is that
agent's. The app shows the same name, and one given there is the backend's too.

Lists durable Run records, including headless Runs and earlier app/Host generations.
List and show include pull requests on the Run's branch or one the agent claimed
(opened, closed, reopened or merged). They show checks while the pull request
is open.
In --json, pullRequests[].source says "run" or "claim" when the backend reports it.
The pullRequests field in --json keeps the last known checks even after a close or merge.
List names any repository the backend cannot ask.
${FOLLOW_PR_HELP}

${REVIEW_HELP}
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
--name accepts plain words in any language, as rename does.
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

Queue lists work waiting in line on the selected backend, in order, with one line saying
why each waits (computer room, login usage limit and reset time, or a removed account,
model or permission). Start launches an item now when it waits only on computer room;
up moves it up one spot (or --first to the front); remove takes it out; limit inspects
or sets how many agents work at once (1-32, or auto for the computer's default).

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
