// The `dure sessions` commands, which list and inspect a backend's Sessions
// without the app and list recent provider sessions, in the command-help.mjs
// shape. `dure ls` (and `dure list`) and `dure inspect` run its list and show.

import { commandGroupHelp } from "./command-help.mjs";

/** The `dure sessions` subcommands, each with the forms that run it. */
export const SESSIONS_COMMANDS = Object.freeze({
  command: "dure sessions",
  title: "dure sessions — list and inspect backend Sessions without the app, and list recent provider sessions",
  rows: [
    {
      name: "list",
      usage: [
        "dure ls [--cursor start|CURSOR] [--backend ID | --all-backends] [--json] [--deadline-ms N] [--probe-budget-ms N] [--alive] [--hide-provider ID...]",
      ],
      summary: ["List managed backend sessions and their liveness"],
    },
    {
      name: "list",
      usage: ["dure sessions list [--cursor start|CURSOR] [--backend ID] [--json] [--deadline-ms N] [--probe-budget-ms N]"],
      summary: ["Query local or remote sessions with bounded reads, without the app daemon"],
    },
    {
      name: "show",
      usage: ["dure sessions show <agent-or-session> [--workspace ID] [--backend ID] [--json]"],
      summary: ["Inspect the exact session runtime and its Agent/pane projection"],
    },
    {
      name: "show",
      usage: ["dure inspect <agent-or-session> [--workspace ID] [--backend ID] [--json]"],
      summary: ["Same as sessions show; an Agent's name or ID shows the Session it runs in now"],
    },
    {
      name: "recent",
      usage: ["dure sessions recent [--json]"],
      summary: ["List recent provider-native sessions (requires the app)"],
    },
  ],
  notes: [
    {
      about: ["list", "show"],
      text: `List and inspect read canonical backend Sessions without requiring a running app.
--deadline-ms takes an integer from 1 to 10000 per backend (default 2500).`,
    },
    {
      about: ["show"],
      text: `inspect accepts a Session ID, not a pane ID. For a pane use:
  dure client pane state <pane-id> --json
  dure client observe --json
Observe includes each pane's session/workspace binding; keep its backend for SSH.
dure spaces show <space-id> joins every pane in a Space to its session liveness.`,
    },
    {
      about: ["show"],
      text: `inspect --json includes conversationId and runtime.conversationIdentity when the
Host has observed them. It does not guess a provider's conversation log path.`,
    },
    {
      about: ["list", "show"],
      text: `IDLE and idleSinceMs say how long, and since when (Unix ms), the Host has seen an
agent waiting at a quiet prompt; runtime.semanticIdleMs is the raw age. IDLE shows
- and idleSinceMs is null while the agent works or needs input or approval, and
when the Host cannot say.`,
    },
    {
      about: ["list", "show"],
      text: `CPU and PROCS, and processLoad ({cpuPercent, processCount, windowMs}), say how
much the Session's provider process tree used over the Host's last few seconds:
percent of one CPU, so two busy cores read 200%, and its live processes,
including sub-agents, shells and test runs. Sessions of every project on the
backend are listed; add --all-backends for the other backends. They show - and
processLoad is null until the Host has measured once, for exited Sessions, and
for Hosts that predate the fact.`,
    },
    {
      about: ["list", "show"],
      text: `ACTIVITY shows error:usage_limit, error:rate_limit or error:provider_error, and
runtime.agentRuntimeState.turnFailure the same reason, when the agent's last
turn failed and its provider said why. Claude reports its 5-hour, weekly and
per-model limits as rate_limit. The reason stays until another turn starts: the
provider does not retry, a reset alone does not wake the agent, and a message
sent before the reset starts a turn that stops the same way. On current Hosts
inbox wakes wait for the reset instead when this machine's usage readings record
it, and are delivered within minutes after it. Hosts that predate the reason show
error.`,
    },
    {
      about: ["list", "show"],
      text: `ACTIVITY shows folder_question when an agent that dure run started stands at
Claude's question whether to trust the folder, before it read anything.
folderQuestion ({agentId, name, backendProfileId}) names the agent, from its Run's
record on this machine's backend; it is null on every other row, for a backend
reached over SSH and when the backend cannot say, and ACTIVITY then shows
input_required. Dure asks the person itself while its app is open there, so this shows
only where it couldn't. They answer in the agent's pane in the app. The brief goes in
after that, so don't send it again.
ACTIVITY shows code_mode_question, and runtime.agentRuntimeState.startupGate says
code_mode, when Claude asks a new agent whether to turn on Code Mode, at each start
until the account says yes. Only a person answers it, in the agent's terminal. An
agent that another agent (also dure run --parent), a schedule or a workflow starts is
not asked, nor is one that goes on after a move, a resume or an update: where the
account has not said yes, it works without Code Mode.
runtime.agentRuntimeState.inputReason says why the Host itself reports
input_required when the provider did not ask: terminal_dialog, first_run_prompt,
resume_choice, held_prompts or start_held. A resume_choice waits for the person to
resume a long conversation from a summary or in full. start_held is an agent that
has reported nothing for 30 seconds after its start: something in its terminal keeps it from starting, and it reads
nothing until a person sees to it. Where the account is not signed in, ACTIVITY shows
signed_out instead, and runtime.agentRuntimeState.startupGate says login.
PROGRESS and runtime.agentRuntimeState.progress are the provider's last activity and
its phase (a tool, thinking), with progress_unconfirmed after five quiet minutes of
thinking: a reason to look, not an exit or a failure. PROGRESS shows unknown where none
is reported. runtime.agentRuntimeState.backgroundWork true beside activity working
means that the turn ended and the prompt takes a message, while work the provider
started still runs; turnCompletedCount, which dure wait follows, rises on a stop that
is done, not on a turn that ended with background work.
When a Host or Chat runtime observes an hour without output and very little CPU
use during a foreground turn, ACTIVITY shows "no output" and the elapsed time.
In --json, activity stays working. runtime.agentRuntimeState.quietSinceMs or
chatRuntime.quietSinceMs gives the start of that quiet interval in Unix
milliseconds. The command keeps running.
runtime.agentRuntimeState.programStatus ({state, blockedKind, app, message}) is what
the program in the terminal reports of itself, not what the Host saw; its message is
text that program chose, and the table shows none of it. Older Hosts and some
providers report neither.`,
    },
    {
      about: ["list", "show"],
      text: `A Chat runtime's provider runs in a Session whose Host is never told when a turn
starts. On such a row, ACTIVITY is what the Agent's conversation says, as the
backend that runs it reads it: working during a turn, otherwise waiting or the
attention it needs. chatRuntime holds it ({agentId, name, interactionSessionId,
timelineEpoch, lifecycle, activity, attention, attentionId, turnFailure,
reasonCode, limitResetsAtMs, limitModels, turnCompletedSequence, accountReference,
backgroundWork, compactingSinceMs, queuedInputs}); it is null on every other row and from backends that predate
it. name is the
Agent's name as that backend records it, null from backends that predate it.
During compaction ACTIVITY shows compacting and its age. In --json activity stays
working during a turn or waiting between turns. The optional field
runtime.agentRuntimeState.compactingSinceMs (chatRuntime.compactingSinceMs
for Chat) gives the start of this compaction in Unix milliseconds when known.
After a turn, ACTIVITY shows waiting+background, activity working and
backgroundWork true while work its provider started, such as a shell or a
subagent, still runs, as on a terminal row. backgroundWork is false when the
provider says none does, and absent during a turn, while the Agent needs
attention, when its provider can't say within a second (Claude's can) and from
backends that predate it. turnFailure is why its last turn failed, shown after
error: in ACTIVITY: the reasons above, authentication_failed,
context_window_exceeded or runtime_replaced. limitResetsAtMs is when the limit
it stopped at resets, as its provider or that machine's usage readings say; it
is null while recovery may still move the Agent and once the Agent runs on
another account. limitModels is the model or group of models that limit is for, null
for a limit of every model. All three are null while the Agent isn't in error, when
nothing says and from backends that predate them. reasonCode names the Agent's own login
that its backend could not start it on while a prompt waits for it, by a code
dure runs resume names for that login: ACTIVITY then shows signed_out, and a
line below the table says why. It is null otherwise and from backends that
predate it.`,
    },
    {
      about: ["list", "show"],
      text: `HELD and heldPrompts ({count, sinceMs}) say how many messages, such as inbox
wakes, the Host refused because unsent text stands at the agent's prompt, and
since when. A sent message that no Enter submitted is such text, and counts as
one of them. They wait until that text is sent or cleared in the terminal; Dure
never sends it. With openedByEnter: true, what a person's Enter opened there,
such as a /status panel, holds them instead, until it is closed. After 5
minutes or 5 messages the row needs input, with inputReason held_prompts for
text and terminal_dialog for what is open. HELD shows - and heldPrompts is null
when none are held, and for Hosts that predate the fact.

On a Chat row, HELD says how many messages wait in the conversation's queue until a
turn can take them, and for how long the oldest has: chatRuntime.queuedInputs
({count, sinceMs}). It counts Dure's own notices too. It is absent when none waits
and from backends that predate it. "long wait" means the oldest message has waited
at least two hours, even on the first listing or if the queue is moving. After 15
minutes, "still queued after turn" and queuedInputs.turnCompletedWhileWaiting: true
mean the backend saw a turn finish while the same message stayed first in line.
Neither tells you which input the turn received or whether delivery failed.
Do not send the messages again.`,
    },
    {
      about: ["list", "show"],
      text: `CONTINUES and recoveryWaits ([{agentId, attemptId, resumeAtMs}]) say when the
backend's recovery continues the row's Agents by itself: after the usage limit
that stopped them resets (see dure recovery --help), or soon after a lost
connection or a provider's fault cut a Claude Code turn off. Read from the
backend that owns the row; plain dure ls asks this machine's backend only when it
already runs. CONTINUES shows - and recoveryWaits is [] when none of them
waits; CONTINUES shows unknown and recoveryWaits is null when that backend
cannot say. For an agent stopped at a limit that recovery does not continue,
CONTINUES says no and when that limit resets, and limitStop ({models, resetsAtMs})
has both: the reset alone starts nothing, so send the agent a message after it.
models names the model or group of models whose limit it is, such as Gemini Models,
and is null when it isn't known to be one's. The login's other models still run:
dure runtime switch AGENT_ID chat|terminal --model MODEL goes on with one of them.
limitStop is null for an agent recovery continues, and where the reset isn't known:
always for a Codex terminal, whose ACTIVITY alone says error:usage_limit.`,
    },
    {
      about: ["list", "show"],
      text: `MODEL and turnModels ([{agentId, selected: {model, effort}, latestTurn: {model,
effort, atMs}, differs}]) say which model and effort the latest turn of each of a live
row's Claude and Codex Agents ran on, as its provider recorded them. selected is what
the Agent is set to; its model is null for the account's default. When a turn asked
since then ran on another model, differs is true and MODEL adds (set to MODEL). latestTurn is
null until a turn is found. MODEL shows - and turnModels is [] when there is nothing to
say; MODEL shows unknown and turnModels is null when the backend that owns the row
cannot say.`,
    },
    {
      about: ["list", "show"],
      text: `LIVE shows resting, and for how long, on an exited Session whose Agent was stopped
while it was idle. Such an Agent keeps its conversation, and a message starts it
again where it can. resting holds it ({agentId, name, sinceMs}), read from the
backend that owns the row; it is null on every other row and when that backend
cannot say. liveness still says what the Host observed, exited.`,
    },
    {
      about: ["list", "show"],
      text: `HOST and hostBuild ({id, version, installedId, installedVersion, state}) name
the Dure release the Session's Host runs. A Host keeps the release it started
with, so after an update a Session that was already running keeps its bugs
until it moves to a new Host. Against the Hmux this command lists through,
state is current, older (HOST adds (older)) or other (HOST adds (not
installed)); a line below the table counts the live Sessions that are not
current. Rows a backend lists stay unknown: it does not say which release it
installs. hostBuild is null when the Host names no build.`,
    },
    {
      about: ["list", "show"],
      text: `FAILURE names the failure Hmux recorded when a Session's provider ended, by its
code and correlation ID. dure sessions show also prints the failure's summary
and, when the provider said (a Claude Chat Session's does), how the provider's
program ended and its last 32 stderr lines (at most 8 KiB), with what looks like
a credential taken out (failure.providerDiagnostic: {exitCode, signal,
stderrTail, stderrTruncated}, null otherwise). Only show reads them; listings
leave them out.`,
    },
    {
      about: ["list", "show"],
      text: `AGENTS and ACCOUNT name the Session's Agents and the account each runs on, as
the app lists them (clientProjection). For a live Session the app names none
for, they name the Chat runtime's Agent, by the name its backend records, and
the account it was started on (chatRuntime), or for a terminal Session, such
as a Run started without a window, they come from this machine's backend when
it already runs (backendProjection, null otherwise; a backend reached over SSH
is not asked, and dure runs show <session-id> names the Agent there). An Agent
goes by the name its backend keeps for it, such as one dure runs rename gave
(givenName on the Agent in --json), where the backend that owns the listing
says it; that is asked once, for all rows. A command that takes an Agent's name
takes that name, and no longer one the Agent had before. ACCOUNT shows unknown
when no Agent is bound to the Session's exact runtime.`,
    },
    {
      about: ["list"],
      text: `For durable Runs after restart, including headless Runs, use dure runs list.`,
    },
    {
      about: ["list"],
      text: `Plain dure ls lists every live Session first, reading the rest of the census when
its first page of 128 rows is full, and fills the page with Sessions that are not
alive. aliveComplete means no live Session is missing from the listing; when rows
are left out, the last line says whether live ones can be among them.`,
    },
    {
      about: ["list"],
      text: `Use --cursor start for the first ordered page, then pagination.nextCursor until null.
Pages are live observations ordered by workspace/session ID, not a frozen snapshot.
complete means the census succeeded; inventoryComplete means no more rows remain
after this page, and observationComplete means every returned row was probed.`,
    },
    {
      about: ["recent"],
      text: `Recent lists provider history through the connected app. It is not a liveness
check; use dure ls --alive for live sessions. With --json, a failure prints one
{kind: "dure.sessions.recent.error", error: {code, message, nextAction}} object
on stderr.`,
    },
    {
      about: ["list"],
      text: `Filtering options (dure ls only):
  --alive                   Show only alive sessions from every census page (exclude exited and unknown)
  --hide-provider ID        Hide sessions from the specified provider ID (can be repeated)
  --all-backends            List every configured backend profile in one table with a
                            BACKEND column; --json adds backendProfileId to each row
                            and a backends array with each backend's status. A backend
                            that cannot be reached is reported with its error and does
                            not hide the others. A backend that two profiles reach
                            with the same host keys is listed once; the other
                            profile is named, with --json as sameBackendAs.
                            Exits 2 only when no backend answered. To page one backend,
                            use --backend ID with --cursor. Not with --backend or --cursor.`,
    },
    {
      about: ["list"],
      text: `When live agents share a name on a backend, the last lines give their IDs,
how many failed to start their last turn and a command to remove those IDs.
--json lists these groups in duplicateAgentNames. An incomplete count says at least.`,
    },
    { about: ["list"], text: "dure list is the same command as dure ls." },
  ],
});

/** The top-level commands that run a `dure sessions` subcommand. */
const SESSIONS_FORMS = Object.freeze({ ls: "list", list: "list", inspect: "show" });

/** The help `dure <command> <args...>` asks for when the command is
 * `dure sessions`, one of its top-level forms, or `help` naming either, as
 * `dure help ls` does; undefined when it asks for none. */
export function sessionsCommandHelp(command, args) {
  if (command === "help") {
    const [named, ...rest] = args;
    return named === "sessions" || Object.hasOwn(SESSIONS_FORMS, named) ? sessionsCommandHelp(named, ["--help", ...rest]) : undefined;
  }
  if (command === "sessions") return commandGroupHelp(SESSIONS_COMMANDS, args);
  if (!Object.hasOwn(SESSIONS_FORMS, command)) return undefined;
  const [first, ...rest] = args;
  // `dure ls --help` asks for list's help, not the group's.
  return commandGroupHelp(SESSIONS_COMMANDS, first === "help" ? [first, SESSIONS_FORMS[command], ...rest] : [SESSIONS_FORMS[command], ...args]);
}
