import { classifyMessageArgs, flagTakenAsMessage, isHelpFlag, misplacedMessageOption, unknownMessageFlag } from "./message-arguments.mjs";
import { checkedIdempotencyKey } from "./cli-options.mjs";
import {
  INVALID_STRUCTURED_PROJECTION, agentDisplayName, listedChatConversation, qualifiedAgentName,
} from "./client-registry.mjs";
import { formatDureSendHeader } from "./contracts/dure-send-header.mjs";
import {
  commandRunsInEveryTerminal, inboxCommandRefusal, promptProvider, providerCommandName, terminalCommandRefusal, terminalCommandTextRefusal,
} from "./provider-command.mjs";
import { MAX_TEXT_INPUT_BYTES, readUtf8Input, readUtf8Stdin } from "./text-input.mjs";
import { deferredWake } from "./deferred-wake.mjs";
import { extractDraftGuard, warnUnguardedDelivery } from "./draft-guard-options.mjs";
import { SendFailure, invalidSendArguments, reportSendFailure, sendTargetUnavailable } from "./send-failure.mjs";
import { followingSuccessor } from "./send-successor.mjs";
import { callerSession } from "./contracts/caller-session.mjs";
import { callerAgent } from "./caller-agent.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { refusedForNow } from "./backend-admission.mjs";
import { appBackendContext, backendProfileQueryContext } from "./backend-query-context.mjs";
import { answerRoute, callerAsClient, identifyCaller, introduceCaller, messagesFromBackend } from "./client-introduction.mjs";
import { isSendBackendUnavailable, requireSendBackend } from "./send-backend-refusal.mjs";
import { sendTargetDelivery } from "./send-delivery.mjs";
import {
  extractToClient, formatMessageStatus, formatToClient, messageStatus, PARENT_PLACEMENT, sendToClient as sendToClientOutbox, sendToLinkedComputer,
} from "./client-outbox-send.mjs";
import {
  sendTargetAgent, commandOn, RESTING_AGENT_HELP, findListedChatAgent, findUnlistedTarget, restingRefusal, sendThroughBackend, sendToRestingAgent,
} from "./send-unlisted-target.mjs";
import { nameOrShortId } from "./short-id.mjs";
import { sessionCensus, wholeSessionPair } from "./session-pair.mjs";

const MESSAGE_OPTIONS = {
  "--file": 1, "--stdin": 0, "--workspace": 1, "--no-enter": 0, "--draft-wait": 1,
  "--ignore-draft": 0, "--track": 0, "--from": 1, "--replaces": 1, "--backend": 1,
  "--json": 0, "--window-label": 1, "--idempotency-key": 1, "--help": 0, "-h": 0,
};
const SEND_OPTIONS = { ...MESSAGE_OPTIONS, "--to-client": 0, "--parent": 0, "--via": 1, "--client": 1 };

const SEND_HELP = `dure send — Send text to an agent

Usage: dure send <name> [options] [--] <text...>
       dure send <name> --file PATH [options]
       dure send <name> --stdin [options]
       dure send <session-id> --workspace <workspace-id> [options] [--] <text...>
       dure send --backend <profile> <name> [options] [--] <text...>
       dure send --to-client <agent> [--client ID] [--json] [--] <text...>
       dure send --to-client --parent [--json] [--] <text...>
       dure send --to-client --via <profile> <agent-id> [--client ID] [--json] [--] <text...>
       dure send --to-client --status <entry-id> [--json]

Options:
  --file PATH            Read exact UTF-8 text from a regular file (up to 64 KiB)
  --stdin                Read exact UTF-8 text from stdin until EOF (up to 64 KiB)
                         Terminal and chat input stay within 64 KiB including the header
  --workspace ID         Exact local managed Session scope, independent of the app registry
  --no-enter             Insert text without submitting; edit the chat draft
  --draft-wait SECONDS   Wait up to SECONDS (0-60, default 30) for unsubmitted user input to clear
  --ignore-draft         Write over unsubmitted user input (Enter sends it with the text); a current
                         local session still holds it for an open question, prompt or dialog,
                         or what the user's Enter opened
  --track                Send through the inbox or Chat and keep a private tracking file.
                         For a waking terminal without an inbox, wait for the first prompt.
  --from NAME            Add a self-chosen label to the dure send header (up to 64 characters)
  --replaces KEY         Let this tracked message replace your older unread one with the same
                         KEY (up to 64 characters), such as a status you keep updating
  --backend PROFILE      Send a tracked message to an Agent on that backend, found in its records
  --json                 Print the delivery receipt, or the failure, as JSON without prompt text
  --to-client AGENT      Leave the message for AGENT on a computer that uses this backend
  --to-client --parent   Leave it for the agent of a computer that started this one
  --to-client --via P ID Leave it for a computer to relay to Agent ID on its profile P
  --to-client --status E Say what became of the message left as entry E; sends nothing
  --client ID            Another computer than the one whose agent started this one, or one
                         of several that take messages from this backend, by its ID or the
                         first 6 or more characters of it
  --window-label LABEL   Select the app window for terminal input or a Chat draft
  --idempotency-key KEY   Reuse a key for the same message in a Chat or through the app broker
  -h, --help             Show this help and send nothing, also after the recipient
  --                     Stop parsing options

The recipient may be an agent name, project/name, Agent ID (such as the sender an inbox
message names), exact local managed Session ID, or the ID of a pane that shows the
Agent (from dure client observe), mounted or not.
A name that Agents in several projects share selects the one in the sending Agent's
own project when exactly one there has it; otherwise nothing is sent and the
candidates are listed. The receipt names the Agent as project/name.
Unregistered Sessions are inspected through Hmux and input is fenced to that generation.
An Agent that the app's list does not name, such as one on a backend without the app, is
found in its backend's own records by Run name, project/name (the project's name as dure
projects list shows it), Agent ID or Run operation ID. Of the Runs that share a name, only
Agents that exist now count, and the rule above for a name several projects share applies.
When more than 8 Runs share a name, only the 8 started last are read. Unless that leaves
one candidate, nothing is sent and the candidates are listed, the ones that run now first.
A terminal Agent takes the text in the Session its backend runs it in now. A Chat agent, also named by the Session its chat runtime runs in, takes it in its
conversation through its backend, never in that runtime's terminal, and the receipt reports
sent, steered or queued only when the backend confirms it. For a Chat the app lists,
--no-enter edits a draft in the app and --window-label can select its window. One whose
list entry lacks its backend or conversation is read once by its Agent ID on the backend
the list places it on (the app's own when it names none), and a submitted message goes
there only if that backend runs it in a chat; a conversation the entry names must still
be its current one.
${RESTING_AGENT_HELP}
A lookup that Hmux cannot finish, or whose Host does not answer in time, is tried up to
three times; if it still fails nothing is written and the same command can be retried.
Use --workspace to disambiguate. Remote input requires a registered Agent or --backend.
When a local Agent's registered Session has exited after a restart or account switch, or,
for terminal input, Hmux reports its Host unreachable (hmux_endpoint_unavailable) with
nothing written, send asks the backend for the Agent's current Session and delivers there
once; a note on stderr names both Sessions and --json reports the Session used in target.
Without a current Session nothing is sent, and the error names the registration and the
Session the name matched. If the backend could not be read (dure_send_target_unreadable),
or has the Agent restarting, in a chat, or resting where no message wakes it (dure_send_target_unavailable), it says
so and what to do next, such as the send that reaches its conversation with --backend. Otherwise (dure_send_session_exited or dure_send_session_unreachable)
it names Agents the app's list records on the same conversation and Agents with similar
names; it does not show whether any of them runs now.
Options may follow the message before --. After --, a separate own option
following message text is refused; put options before -- or quote them inside the message.
Unknown flags are refused before -- unless quoted inside the message.
Choose exactly one text source. Newlines and whitespace in file/stdin are preserved.
Enter is sent by default; use --no-enter to insert without submitting.
Terminal input never merges into text the user has typed but not submitted: text and
Enter are one Host transaction, written only while the target has no such draft. A send
waits up to --draft-wait for the draft to clear; if it remains the send fails with
hmux_input_draft_pending and nothing written. The draft clears when the user submits it or
erases every typed character with Backspace; input Dure cannot count (completion, history
recall, a word erase) stays a draft until Enter. The message sent before yours holds the
guard as well, until the agent has taken it: mostly at once, at most some seconds. If the
agent dropped its Enter, as Claude Code does while it reads pictures the message names, a
current session presses Enter for it again. A message that stands there even then shows in
dure ls as waiting, and after five minutes the agent's lead hears of it. The guard also holds while the agent
reports a question or approval prompt it has not moved past, shows a dialog its program
reports open or a first-run question it asks before it starts, has not got past its start
(as when its account is not signed in), or has not taken the brief it was started with, so a message never becomes the answer only the user should give and
never goes before that brief. After the user's Enter it holds until the agent starts new work
or Dure sees its prompt again, as that Enter may have opened a list or panel (such as /model).
Retry later or use --track. --ignore-draft writes over the user's draft, and its Enter sends
that draft with the text, so use it only when the user asks. A current local session still
holds it up to --draft-wait for a question, approval prompt, dialog, the user's Enter or a
brief, and never takes it as their answer; through the Dure app (SSH agents,
--idempotency-key, --window-label) or to a session started before guarded writes over a
draft it goes as typed, with a warning, and answers what is open. To answer a dialog
for the user when they ask, use dure send-keys --ignore-draft. A session started before
the guard existed receives ordinary input, with a warning on stderr; restart that session
to guard it. A session started before the guard covered program dialogs, or the user's
Enter, doesn't wait for them, and one started before guarded writes over a draft takes
--ignore-draft as ordinary input, with a warning; restart it after updating Dure. A
program stopped while it reports a dialog can leave that report standing in a shell
without prompt marks, which holds every guarded send, with --ignore-draft too, until a
program reports again or the terminal resets; dure send-keys --ignore-draft still writes
keys then.
dure enter waits for the same guard before its Enter, and dure send-keys before each
Enter or digit, which it writes as one guarded write with the keys before it.
Every send starts with a header the CLI builds: "[dure send · from AGENT] " when it runs
for an Agent, in that Agent's managed Session or a Chat agent's tool shell, or
"[dure send · unregistered] " otherwise. AGENT is the name the app's Agent list shows or,
for an Agent the list does not have, the name of the Run that started it, when this
computer's backend has one.
There is no option to leave it off. --from adds " · label NAME" inside the header; NAME
is chosen by the sender. A tracked message carries the header as its title and keeps its
body exact, but for the line that says how to answer a sender on another computer (see
--backend). A provider command such as "/compact" (input whose first word is /name, as the
chat composer reads it) is sent exactly as written, without the header, and cannot take --from.
One that would not run is refused with nothing sent (dure_send_target_unavailable): to a
durable inbox (--track, --to-client, or --backend to a terminal agent), to a Chat of a
provider other than Claude Code, or to such a provider's terminal while a turn runs there,
which may drop it; send it again when the turn ends. With --idempotency-key a running turn
is not checked. Claude Code runs one sent during a turn by itself. A terminal takes a long
command for pasted text, a message: one over 800 characters (a tab counts as 4) or 3 lines
to Claude Code, or over 1,000 characters to Codex, is refused with nothing sent
(dure_send_command_too_long), also with --no-enter. Claude Code takes fewer lines in a
terminal of under 12 rows, which is not checked. So is text after a Codex command that takes
none, such as /compact. Shorten it, or send the details first as a message.
The header marks input that an agent or script sent through dure send. It is not a
security control: a missing header does not prove that a person typed the text. Approvals
for money, limits or credentials must come from the person in the app, not relayed text.
Inbox and Chat messages sent with --track require a managed Session or a Chat agent, and support
'dure wait --message <receiptPath>'. A tracked message to a Chat agent is its conversation
input, headed as without --track and sent through the backend it runs on, which the app's
list names for an Agent it lists; nothing is sent when that backend cannot be reached or
the conversation there is not the one the list shows. Its receipt names the input
(inputId) and the tracking file, and 'dure wait --message' follows it until a turn takes it
up, or reports that it was dropped. What follows about the inbox applies to the others.
A current backend also records who sent a tracked message: the Agent the backend resolves
from the Session the CLI runs in, and the --from label apart from it. Like the header,
neither is an authenticated identity. When that
Agent sends the same title and text again before the target reads the first, the older
copy stays in the inbox and the newest takes over its held wake. --replaces KEY does the
same for any text: the newest message with that KEY from the same Agent and label takes
over the held wake of the older unread one, which stays in the inbox, still readable. It
needs a tracked message in an inbox, which a Chat agent's conversation is not, and a
backend that records replace keys; otherwise nothing is sent. A label alone, or a send
from outside an Agent's Session, never replaces.
Tracked send cannot be combined with --no-enter, --idempotency-key, --window-label,
--draft-wait or --ignore-draft. These options are for untracked input.
An Agent whose Run was started with 'dure run --send-delivery inbox' takes dure send only
through its durable inbox: every send to it is a tracked message, as with --track. Those
options and provider commands such as /compact are refused for it, a target
without an inbox refuses, a Chat agent also with --track, and nothing falls back to terminal
input. Before each send without --track, and each tracked send to a Chat agent, the CLI
reads the target's Run records from its backend. A backend that refuses the read because it
is busy or switching to a new generation is asked again for about four seconds; if the read
still fails, nothing is sent. The choice belongs to the Run and nothing changes it later.
dure send-keys still writes keys to a terminal.
When the target's wake is held (unsubmitted input or a turn in progress), the output says
why; --json reports it as diagnostic. The message stays in the inbox; do not resend.
When the backend refuses a tracked message or does not answer in time, the send reads it
back once and never resubmits it: a message the backend stored is reported accepted. A
refused message it never stored fails with message_submission_refused, names the refusal
code and keeps no tracking file, and can be sent again. Any other outcome stays unknown,
since a backend that did not answer may still store the message; read its state with
'dure wait --message <receiptPath> --timeout 0' and do not resend.
Terminal receipts prove bytes were written to the PTY, not provider acceptance.
--backend PROFILE sends to an Agent on the backend that profile reaches, found in that
backend's own records as above and never in the app's list, and the message is tracked,
as with --track. From an agent of this computer to an Agent on a remote backend whose
agents may message this computer's agents, named with --backend or placed there by the
app's list, the header names the sender as dure send --to-client reaches it there,
'<Agent ID> on client <computer ID>', and the message ends with the line that answers it
from there: "Answer: \`dure send <first 8 characters of the Agent ID> <text>\`" when dure
there and this computer's backend both find an agent by that beginning, else "To answer it,
run \`dure send --to-client <Agent ID> --client <computer ID> <text>\`." When this
computer's backend says that messages from agents there are off, the line is left out,
and the sender is told on stderr that answers can't reach it until the person here runs
dure profiles messages <ID> on; a line that would take the message over 64 KiB is left
out too, and stderr quotes it. Once that backend took the message, this
computer records that the agent wrote there, so that while the person here consents with
scope introduced (dure profiles messages), answers from that backend reach it. --replaces
works only on this computer's own backend.
--to-client, as the first option, leaves a plain-text message (up to 16 KiB) for an agent
on a computer that uses this backend, named as on that computer (an Agent ID or a name). It waits in this
backend until that computer reads it over the backend profile it holds and puts it in its
agent's inbox, which it does only while its person lets this backend's agents message
theirs (dure profiles messages there). The backend names the sending agent itself, from
the agent this command runs in, so it works only inside an agent of this backend. An agent
that an agent of a computer started here (dure run --backend there) sends to that computer,
and --to-client --parent sends to that agent itself, by its Agent ID. Otherwise the message
goes to the one computer that reads this backend, and with several, --client names one.
Without --to-client, an Agent ID or its beginning that names nothing here goes the same way.
--to-client --via PROFILE AGENT_ID leaves it for that computer to relay to the agent with
that Agent ID on another backend it reaches by PROFILE (names there aren't looked up). When a
computer that doesn't relay reads, this backend settles it unsupported. Nothing is written
to a terminal.
The receipt of --to-client says, when others wait too, how many messages wait in this backend
for the agent as you named it and how old the oldest is, and gives the command that looks the message up:
--to-client --status ENTRY_ID says whether it is waiting, was delivered, or was not. Inside
the agent that sent it, the first 6 or more characters of the ID do. It never says why: that
is the computer's to know. For one that was not delivered it lists the sends to try instead,
the same whatever the reason (nextStep with --json). A settled message is forgotten within 7 days. A send refused
because too many wait says which limit that is, what waits there and when that computer last read.
A target whose dure ls ACTIVITY shows error:usage_limit or error:rate_limit
stopped at its provider's limit: a message sent before the limit resets starts a
turn that stops the same way. On current Hosts a tracked message waits instead
while this machine's usage readings show that limit has not reset: its wake is
held until the reset, until someone types into the agent's terminal or until its
conversation continues, and is delivered within minutes after that. Without such
a message the reset alone does not wake the agent.
The provider owns whether Enter submits immediately or queues terminal input.
Nothing reports later whether the agent read terminal input: a provider stopped at a
usage limit or signed out leaves it unread. When you need to know, send with --track;
'dure wait --message <receiptPath> --timeout 0' then reports the message queued, its
wake held, or read, and without --timeout 0 it waits until the agent reads it.
Chat messages go to the conversation on its backend even when the app lists the Agent.
Only a draft needs the app. Its receipt says drafted.
A receipt that says queued also says what the message waits for, and prints the command that shows when
a turn took it (Track:); do not send it again. --json gives both as diagnostic.message and
diagnostic.follow. If a Chat provider has exited, the conversation can queue the message and restart it;
the receipt says when it couldn't restart or waits for its sign-in. A message queued for a Chat agent that hibernated wakes it on a current backend.
With --no-enter, review the structured chat draft and use Send when ready.
Errors go to stderr with non-zero exit status; uncertain delivery is not retried, only
checked: a Chat send asks again for the same message, which never arrives twice. With
--json a failure is also one dure.send/v1 report on stdout, with ok false and error.code,
error.message and error.deliveryState: not_sent when nothing reached the target, so the
same send may be repeated once its cause is resolved, or outcome_unknown when it may have,
so read the target before sending again. A backend failure behind it is error.cause; its
disposition retry_same says the backend expects the same request to succeed later.
A process watchdog timeout has deliveryState=outcome_unknown. Read and inspect the
target before retrying; a missing receipt does not prove the message was not sent.
For app connection failures, use dure diagnostics --json in the same channel.
Its recovery checks distinguish app availability from backend and session health.
`;

function extractSource(args) {
  const remaining = [];
  let source;
  for (let index = 0; index < args.length; index += 1) {
    const argument = args[index];
    if (argument === "--") {
      remaining.push(...args.slice(index));
      break;
    }
    if (argument !== "--stdin" && argument !== "--file") {
      remaining.push(argument);
      continue;
    }
    if (source !== undefined) throw new Error("Choose exactly one input source");
    if (argument === "--stdin") source = 0;
    else {
      source = args[++index];
      if (!source || source.startsWith("-")) {
        throw new Error("--file requires a path (prefix option-like paths with ./)");
      }
    }
  }
  return { source, remaining };
}

const MAX_SENDER_CHARACTERS = 64;

/** The sender's own words about a message, by flag: one trimmed line each. */
const SENDER_FLAGS = { "--from": "a sender name", "--replaces": "a key" };

function senderValue(flag, value) {
  const text = value?.startsWith("-") ? "" : value?.trim();
  if (!text) throw new Error(`${flag} requires ${SENDER_FLAGS[flag]}`);
  if (/[\p{Cc}\p{Zl}\p{Zp}]/u.test(text)) throw new Error(`${flag} must be one line without control characters`);
  if ([...text].length > MAX_SENDER_CHARACTERS) {
    throw new Error(`${flag} accepts at most ${MAX_SENDER_CHARACTERS} characters`);
  }
  return text;
}

/** `--from NAME` and `--replaces KEY` precede `--` like the other send flags.
 * The shared option parser would otherwise consume them silently, so send
 * reads them first. */
function extractSender(args) {
  const remaining = [];
  const values = {};
  for (let index = 0; index < args.length; index += 1) {
    const argument = args[index];
    if (argument === "--") {
      remaining.push(...args.slice(index));
      break;
    }
    if (!Object.hasOwn(SENDER_FLAGS, argument)) {
      remaining.push(argument);
      continue;
    }
    if (values[argument] !== undefined) throw new Error(`Choose ${argument} once`);
    values[argument] = senderValue(argument, args[++index]);
  }
  return { sender: values["--from"], replaceKey: values["--replaces"], remaining };
}

/** Options only terminal and chat input have. An inbox message is always
 * submitted, is tracked by its receipt file instead of an input key, and has
 * no draft or app window. */
const TERMINAL_ONLY_OPTIONS = [
  ["--no-enter", (opts) => !opts.enter],
  ["--deadline-ms", (opts) => Object.hasOwn(opts, "deadlineMs")],
  ["--idempotency-key", (opts) => opts.idempotencyKey !== undefined],
  ["--window-label", (opts) => opts.windowLabel !== undefined],
];

/** A send to an Agent that takes dure send only through its durable inbox,
 * in a form only terminal input has. */
const inboxOnly = (message) => new SendFailure("dure_send_inbox_only", message);

function inboxRefusal(reason, flags) {
  return inboxOnly(`${reason}; ${flags.join(", ")} ${flags.length === 1 ? "applies" : "apply"} only to terminal input. Nothing was sent.`);
}

const UNGUARDED_CAUSE = {
  app: "the running Dure app predates draft-guarded input. Restart the updated Dure app",
  hmux: "the selected hmux predates draft-guarded input. Update Hmux",
};
/** Why --ignore-draft went as ordinary input, by the route it took. */
const OVER_DRAFT_UNGUARDED_CAUSE = {
  app: "the running Dure app predates draft-guarded input; restart the updated Dure app",
  app_route: "input through the Dure app writes --ignore-draft as typed",
  hmux: "the selected hmux predates guarded writes over a draft; update Hmux",
};

/** A guarded request that came back as ordinary input never checked the
 * user's draft, or for --ignore-draft an open prompt or dialog; say so
 * without changing the delivery receipt. */
export function warnUnguarded(command, agent, input, draftGuard) {
  const receipt = input?.receipt;
  if (!draftGuard || !receipt || receipt.kind || receipt.atomic === true) return;
  if (draftGuard.overDraft) {
    warnUnguardedDelivery(command, agent.name, OVER_DRAFT_UNGUARDED_CAUSE[input.unguardedReason] ??
      "its Hmux runtime predates guarded writes over a draft; restart that session", true);
    return;
  }
  warnUnguardedDelivery(command, agent.name, UNGUARDED_CAUSE[input.unguardedReason] ??
    "its Hmux runtime predates draft-guarded input. Restart that session");
}

/** The Agent a receipt names: as qualifiedAgentName, by its short ID when it
 * has no name but its ID (short-id.mjs). */
const receiptName = (agent) => nameOrShortId(qualifiedAgentName(agent), agent.id);

/** The stdout report of one accepted send. A durable message whose wake the
 * Host held carries the diagnostic `dure wait --message` gives. A queued Chat
 * message carries what it waits for and the command that follows it. Terminal
 * input carries no read signal, so its receipt names the tracked path when
 * `opts.trackable` says so. */
export function formatDelivery(agent, input, opts) {
  const diagnostic = input?.receipt?.kind === "durable_message" ? deferredWake(input.receipt.deliveries) : input?.diagnostic;
  if (opts.json) {
    return `${JSON.stringify({
      apiVersion: "dure.send/v1", ok: !input.exitCode || (input.exitCode === 124 && input.firstPrompt?.state === "held"),
      target: { agentId: agent.id, sessionId: input.sessionId, workspaceId: input.workspaceId },
      receipt: input.receipt,
      ...(input.firstPrompt ? { firstPrompt: input.firstPrompt } : {}),
      ...(diagnostic ? { diagnostic } : {}),
    })}\n`;
  }
  if (input?.receipt?.kind === "durable_message") {
    return `Message accepted.\n${diagnostic ? `${diagnostic.message}\n` : ""}Track: dure wait --message ${JSON.stringify(input.receipt.receiptPath)} --json\n`;
  }
  if (input?.receipt?.kind === "structured_chat") {
    const woke = input.receipt.woke ? " after waking it" : "";
    const track = input.receipt.receiptPath
      ? `Track: dure wait --message ${JSON.stringify(input.receipt.receiptPath)} --json\n`
      : diagnostic?.follow ? `Track: ${diagnostic.follow}\n` : "";
    return `\x1b[32m✓\x1b[0m ${receiptName(agent)} chat · ${input.receipt.delivery}${woke}\n${diagnostic ? `${diagnostic.message}\n` : ""}${track}`;
  }
  if (input?.firstPrompt) return `${diagnostic.message}\n${diagnostic.follow ? `Track: ${diagnostic.follow}\n` : ""}`;
  if (input?.receipt?.kind === "resting_agent") {
    return `\x1b[32m✓\x1b[0m ${receiptName(agent)} was resting · woken with your message${
      opts.trackable ? "; use --track to learn when it is read" : ""}\n`;
  }
  const recordId = input?.receipt?.submit?.recordId ?? input?.receipt?.text?.recordId;
  const receipt = recordId ? ` · receipt ${recordId}` : "";
  const guarded = input?.receipt?.atomic === true ? " (one draft-guarded write)" : "";
  const unread = opts.trackable ? "; use --track to learn when it is read" : "";
  return `\x1b[32m✓\x1b[0m ${receiptName(agent)} · written to PTY${opts.enter ? " + Enter" : ""}${guarded}${receipt} · provider acceptance unconfirmed${unread}\n`;
}

function printDelivery(agent, input, opts) {
  warnUnguarded("dure send", agent, input, opts.draftGuard);
  if (opts.enter && input?.backgroundWork) process.stderr.write(
    "Dure marks this agent busy with background work. It may read your message later. Use dure run for a separate task.\n");
  process.stdout.write(formatDelivery(agent, input, opts));
  if (input?.exitCode) process.exitCode = input.exitCode;
}

/** Whether a send goes through the durable inbox: an explicit --track, or a
 * target whose Run chose inbox delivery when it started (send-delivery.mjs).
 * That choice never falls back to terminal input: what has no inbox form is
 * refused, and so is a send whose target's choice cannot be read. A Chat agent
 * has no inbox: what needs one is refused, tracked or not, and otherwise
 * --track sends it conversation input, tracked there (chat-input-tracking.mjs). */
async function deliveryRoute({ track, replaces, agent, text, terminalOnly, sendDelivery }) {
  const name = typeof agent === "string" ? agent : agentDisplayName(agent);
  const chat = typeof agent !== "string" && agent.chat === true;
  if (chat && replaces) {
    return { refusal: invalidSendArguments(`${name} is a Chat agent: dure send reaches it through its conversation, ` +
      `which has no inbox for --replaces. Send without --replaces; dure transcript ${agent.id} shows the ` +
      "conversation. Nothing was sent.") };
  }
  const command = providerCommandName(text);
  if (track && !chat) return command ? { refusal: inboxCommandRefusal(name, command) } : { inbox: true };
  let delivery;
  try {
    delivery = await sendDelivery(agent);
  } catch (error) {
    // --track to an inbox needs the same backend, so only a readable backend
    // leaves it open; a Chat agent's --track reads the same choice.
    if (isSendBackendUnavailable(error)) return { refusal: error };
    // A backend that refused the read for now was asked again already (#3099).
    const next = refusedForNow(error.cause) ? "Sending again won't deliver it twice."
      : chat ? "Retry." : "Retry, or send with --track.";
    return { refusal: new SendFailure("dure_send_delivery_unreadable",
      `Could not read how ${name} takes dure send input: ${error.message}. Nothing was sent. ${next}`,
      { cause: error.cause }) };
  }
  if (delivery !== "inbox") return { inbox: false };
  const reason = `${name} takes dure send only through its durable inbox, as chosen when its Run started`;
  if (chat) return { refusal: inboxOnly(`${reason}, and it runs as a Chat agent now, which has no inbox. Nothing was sent.`) };
  if (terminalOnly.length) return { refusal: inboxRefusal(reason, terminalOnly) };
  if (command) {
    return { refusal: inboxOnly(`${reason}; a provider command such as /compact runs only as terminal input. Nothing was sent.`) };
  }
  process.stderr.write(`${name} takes dure send only through its durable inbox; sending a tracked message.\n`);
  return { inbox: true };
}

/** The Agent the app's list names, as dure send reaches it: `{ agent }`, or
 * `{ refusal }`. One the list carries with an interaction profile is a Chat
 * agent here (`chat: true`), as one its backend found is
 * (send-unlisted-target.mjs). A profile that is not a whole Chat profile is
 * read once by its exact Agent ID on the backend the list places it on
 * (`findListed`, findListedChatAgent) before a submitted message; a draft
 * lives in the app, which cannot show that entry, so it reaches nothing. */
async function listedSendTarget(listed, { enter, findListed }) {
  if (typeof listed === "string" || listed.interactionProfile == null) return { agent: listed };
  if (listedChatConversation(listed)) return { agent: { ...listed, chat: true } };
  return enter ? findListed(listed)
    : { refusal: sendTargetUnavailable(`${INVALID_STRUCTURED_PROJECTION} Nothing was sent.`) };
}

/** The value `read()` returns; what it throws is the caller's input at fault. */
async function fromInput(read) {
  try {
    return await read();
  } catch (error) {
    throw invalidSendArguments(error.message);
  }
}

/** The name the dure send header gives the sender: the Agent this CLI runs
 * for (callerAgent). None outside an Agent, or when it is not known or not one
 * Agent; that never stops a send. */
async function senderName(scope) {
  const { agents } = await callerAgent(scope);
  return agents.length === 1 ? agentDisplayName(agents[0]) : undefined;
}

const printSendHelp = () => void process.stdout.write(SEND_HELP);

export async function runSendCommand(args, dependencies) {
  let missing;
  try {
    if (args[0] === "--to-client" && args[1] === "--status") return await runMessageStatus(args.slice(2), dependencies);
    const asked = checkMessageArgs(args, {
      leadingPositionals: args[0] === "--to-client" && args[1] === "--parent" ? 0 : 1, help: true,
    });
    if (asked === "help") return printSendHelp();
    return await sendCommand(args, dependencies, (scope) => { missing = scope; });
  } catch (error) {
    // The option parser says whether JSON was asked for, as it does for a
    // receipt, also when the send failed before its own options were read:
    // for a message to a computer, from what follows its own flags, which
    // the shared parser would read otherwise (`--parent` takes a value there).
    if (missing && error?.deliveryState === "not_sent" &&
        ["dure_send_target_unavailable", "dure_send_target_not_found"].includes(error.code)) {
      const { missingTargetHint } = await import("./handoff.mjs");
      error.message += await missingTargetHint(missing);
    }
    const json = Boolean(dependencies.parseOptions(ownOptions(args)).json);
    const fail = error?.exitCode === 2 ? (message) => dependencies.fail(message, 2) : dependencies.fail;
    return reportSendFailure(error, { json, fail });
  }
}

const misusedOption = (message) => Object.assign(invalidSendArguments(message), { exitCode: 2 });

/** What the message arguments ask for: "ok" or "help". A misplaced option is refused. */
function checkMessageArgs(args, settings) {
  const { outcome, token } = classifyMessageArgs(args, { options: SEND_OPTIONS, ...settings });
  if (outcome === "error") throw misusedOption(misplacedMessageOption(token));
  return outcome;
}

/** `--to` is what an agent reaches for first, and no option of send. */
const NO_TO = 'dure send takes no --to: the recipient is the first word, as in dure send worker "text". Nothing was sent.';
const unknownSendFlag = (flag, flags) => (flag === "--to" ? NO_TO : unknownMessageFlag(flag, flags, "message"));

/** Whether the words the option parser left ask for the usage instead of
 * being a message. Words that can't be sent as one are refused. */
function asksForUsage(opts, source, leadingPositionals, args) {
  checkMessageArgs(opts.rest, { literal: true, leadingPositionals });
  const flag = flagTakenAsMessage(opts, 0, Object.keys(SEND_OPTIONS));
  if (isHelpFlag(flag)) return true;
  const flagAsRecipient = leadingPositionals > 0 && flag !== undefined && opts.rest[0] === flag;
  if (!flagAsRecipient && source !== undefined && opts.rest.length > leadingPositionals) {
    throw invalidSendArguments("Choose exactly one input source: argv text, --file, or --stdin");
  }
  if (flag !== undefined) {
    if (flagAsRecipient || opts.rest.length > leadingPositionals + 1) {
      throw misusedOption(unknownSendFlag(flag, Object.keys(SEND_OPTIONS)));
    }
    throw misusedOption(`${flag} reads as an option, not a message. To send it as the message, put it after --. Nothing was sent.`);
  }
  // The shared parser also consumes other commands' flags and their values.
  // Client routing is already removed. Exact Session lookup takes --deadline-ms before --.
  const options = { ...MESSAGE_OPTIONS, "--deadline-ms": 1 };
  const { outcome, token } = classifyMessageArgs(args, { options, leadingPositionals, rejectUnknown: true });
  if (token === "--parent") throw misusedOption(PARENT_PLACEMENT);
  if (outcome === "unknown") throw misusedOption(unknownSendFlag(token, Object.keys(options)));
  return false;
}

/** `args` without a message to a computer's own flags, when it is one. */
function ownOptions(args) {
  try {
    return extractToClient(args).remaining;
  } catch {
    return args;
  }
}

/** The text a send takes from `source`: the argv `words`, a --file path or
 * --stdin (0). */
function inputText(source, words) {
  return fromInput(async () => {
    if (source === 0 && process.stdin.isTTY) {
      throw new Error("--stdin requires piped or redirected input, terminated by EOF");
    }
    return source === undefined ? words.join(" ") : source === 0 ? await readUtf8Stdin() : readUtf8Input(source);
  });
}

/** One `dure send`; every way it fails is thrown as a SendFailure. */
async function sendCommand(args, {
  parseOptions, loadRegistry, send, sendExactSession, targetBackend, sendTracked,
  sendDelivery, findSuccessor, readSession = async () => null, sendToClient = sendToClientOutbox,
  requestBackend = performBackendProfileRequest, environment = process.env,
  resolveAgent = (registry, query) => sendTargetAgent(registry, query, { environment, targetBackend, requestBackend }),
  namedBackend = (id) => backendProfileQueryContext({ backendSpecified: true, backend: id }),
  identify = identifyCaller, introduce = introduceCaller, messagesFrom = messagesFromBackend, callerBackend,
  ownBackend = appBackendContext,
}, onMissing) {
  const target = await fromInput(() => extractToClient(args));
  if (target.toClient !== undefined) return runSendToClient(target, { parseOptions, targetBackend, sendToClient });
  const { sender, replaceKey, remaining: unattributed } = await fromInput(() => extractSender(target.remaining));
  const { source, remaining: unsourced } = await fromInput(() => extractSource(unattributed));
  const guard = await fromInput(() => extractDraftGuard(unsourced));
  const remaining = guard.remaining;
  const terminator = remaining.indexOf("--");
  const track = remaining.some((arg, index) => arg === "--track" && (terminator < 0 || index < terminator));
  const opts = parseOptions(remaining.filter((arg, index) => !(arg === "--track" && (terminator < 0 || index < terminator))));
  if (asksForUsage(opts, source, 1, remaining)) return printSendHelp();
  // Removing --from or --draft-wait can put a message word next to a key with no value.
  checkedIdempotencyKey(parseOptions(args).idempotencyKey, (message) => { throw misusedOption(message); });
  opts.draftGuard = guard.draftGuard;
  const terminalOnly = [...TERMINAL_ONLY_OPTIONS.filter(([, used]) => used(opts)).map(([flag]) => flag), ...guard.flags];
  // --backend names the backend whose Agent takes a tracked message.
  const tracked = track || opts.backendSpecified;
  if (tracked && terminalOnly.length) {
    throw invalidSendArguments(`${track ? "--track" : "--backend"} sends a message that is always submitted and followed by its tracking file; ` +
      `${terminalOnly.join(", ")} ${terminalOnly.length === 1 ? "applies" : "apply"} only to untracked input. Nothing was sent.`);
  }
  if (remaining.includes("--workspace") && !opts.workspace) throw invalidSendArguments("--workspace requires an ID");
  if (opts.backendSpecified && (!opts.backend || opts.backend.startsWith("-"))) {
    throw invalidSendArguments("--backend requires a backend profile ID. Nothing was sent.");
  }
  if (!opts.rest[0]) throw invalidSendArguments("An Agent name or Hmux session identity is required.");
  let named = opts.backendSpecified ? requireSendBackend(await namedBackend(opts.backend)) : undefined;
  const backendOf = named ? async () => named : targetBackend;
  const repickBackend = async (entry) => {
    if (!opts.backendSpecified) return targetBackend(entry);
    const next = await namedBackend(opts.backend);
    if (next?.profile && !next.error) named = next;
    return next;
  };
  // The named backend's own records name its Agents, not the app's list.
  const registry = named ? { agents: [] } : loadRegistry();
  // A Session and workspace as `dure ls` shows them, by their beginnings.
  const pair = opts.workspace === undefined ? null : await wholeSessionPair({ sessionId: opts.rest[0],
    workspaceId: opts.workspace, registry, list: (keep) => sessionCensus(keep, { backend: named ?? null }) });
  if (pair?.error) throw invalidSendArguments(`${pair.error.message}\nNothing was sent.`);
  if (pair) [opts.rest[0], opts.workspace] = [pair.sessionId, pair.workspaceId];
  const listed = await resolveAgent(registry, opts.rest[0]);
  let text = await inputText(source, opts.rest.slice(1));
  if (!text) throw invalidSendArguments("Input text must not be empty");
  // A target the app's list does not name is looked up on its backend. The
  // project of the Agent this CLI runs for narrows a name only on its own
  // backend: another backend is never asked about this computer's Session.
  let found = null;
  if (typeof listed === "string") {
    let lookupBackend = await backendOf(listed);
    const caller = elsewhere(lookupBackend) ? {} : environment;
    found = await findUnlistedTarget(listed, opts, {
      backend: lookupBackend, pickBackend: () => repickBackend(listed),
      onBackend: (next) => { lookupBackend = next; }, requestBackend, environment: caller,
    });
    if (!opts.workspace && (found.notAgent || found.refusal?.code === "dure_send_target_not_found")) {
      onMissing({ backend: lookupBackend, requestBackend, environment: caller, registry,
        backendSpecified: opts.backendSpecified, target: listed, source });
    }
    // An Agent ID or its beginning that names nothing here may name the agent
    // of the computer whose message came here, as its answer line does (#2924).
    const plain = !tracked && !opts.workspace && sender === undefined && replaceKey === undefined && !terminalOnly.length;
    const left = found.notAgent && plain
      ? await sendToLinkedComputer(listed, text, { backend: lookupBackend, environment: caller, request: requestBackend, sendToClient })
      : undefined;
    if (left) return void process.stdout.write(formatToClient(left.to, left.receipt, { json: opts.json }));
  }
  const selected = found ?? await listedSendTarget(listed, { enter: opts.enter,
    findListed: async (entry) => findListedChatAgent(entry, {
      backend: await backendOf(entry), pickBackend: () => repickBackend(entry), requestBackend,
    }) });
  if (selected.refusal) throw selected.refusal;
  const { agent } = selected;
  if (terminalOnly.includes("--deadline-ms") && typeof agent !== "string") {
    throw misusedOption("--deadline-ms applies only to exact Session lookup. To send it as text, put it after --.");
  }
  // What a failed Session lookup says of a target that names no Agent.
  opts.notAgent = found?.notAgent;
  // A Chat agent its backend found was looked up with --workspace, if given,
  // and one that rests has no Session; any other must run its Session there.
  if (typeof agent !== "string" && !found?.agent.chat && !agent.dormant && opts.workspace &&
      opts.workspace !== agent.runtimeBinding?.workspaceId) {
    throw invalidSendArguments("--workspace does not match the selected Agent session");
  }
  let backend = await backendOf(agent);
  // A target on another backend than the one this CLI runs for, as --backend
  // names it or the app's list places it: the Session this CLI runs in means
  // nothing there, and the sender is named as that backend's dure send
  // --to-client reaches it, when it may (callerAsClient).
  const remote = elsewhere(backend);
  if (remote && replaceKey !== undefined) {
    throw invalidSendArguments(`--replaces needs the backend to know the sending Agent, and ${backend.profile.id} ` +
      "does not run it. Send without --replaces. Nothing was sent.");
  }
  const route = await deliveryRoute({
    track: tracked, replaces: replaceKey !== undefined, agent, text, terminalOnly,
    sendDelivery: sendDelivery
      ? (target) => sendDelivery(target, backend)
      : (target) => sendTargetDelivery({
        target, backend, requestBackend,
        pickBackend: () => repickBackend(agent),
        onBackend: (next) => { backend = next; },
      }),
  });
  if (route.refusal) throw route.refusal;
  const { inbox } = route;
  if (replaceKey !== undefined && !inbox) {
    throw invalidSendArguments("--replaces applies only to a tracked message, which waits in the inbox; send with --track. Nothing was sent.");
  }
  // A provider command must start the input, as the chat composer reads it.
  const command = providerCommandName(text);
  if (command && sender !== undefined) {
    throw invalidSendArguments("--from cannot label a provider command such as /compact; it is sent exactly as written. Nothing was sent.");
  }
  // An inbox message carries the header as its title and keeps its body
  // exact, but for the line that says how to answer an agent of this
  // computer from that backend; a provider command goes without either, and
  // names no sender there.
  const client = remote && !command ? await callerAsClient(backend, { environment, identify }) : undefined;
  const header = command ? undefined : formatDureSendHeader({
    agentName: client ? `${client.agentId} on client ${client.clientId}`
      : await senderName({ loadRegistry: named ? loadRegistry : () => registry, environment,
        callerBackend, requestBackend }),
    label: sender,
  });
  opts.messageTitle = header;
  // The message ends with the send that answers the sender from there, as
  // the header names it, unless no answer could reach the sender now or the
  // line doesn't fit in the message.
  const answer = withAnswerLine(text, await answerRoute(backend, client, { messagesFrom, ownBackend }),
    inbox ? (body) => body : (body) => `${header} ${body}`);
  text = answer.text;
  // A tracked message also names its sender as data: the backend resolves the
  // Session to its Agent, and keeps the label and replace key apart from it.
  opts.messageSender = { ...(remote ? {} : { session: callerSession(environment) }), label: sender, replaceKey };
  // Once that backend took the message, this computer records that the
  // sender wrote there, so that its agents' answers may reach the sender. A
  // draft (--no-enter) may never be sent, and introduces nobody. Either way
  // the sender learns why the message doesn't say how to answer it.
  const afterSending = async () => {
    if (client && opts.enter && !await introduce({ profileId: backend.profile.id, caller: { agentId: client.agentId } })) {
      process.stderr.write(`Sent, but this computer's backend didn't record that ${client.agentId} wrote to ` +
        `${backend.profile.id}: answers from there reach it only while consent there has scope any ` +
        "(dure profiles messages).\n");
    }
    if (answer.unsaid) process.stderr.write(`${answer.unsaid}\n`);
  };
  // Terminal input with an inbox form: no terminal-only option, no provider command.
  opts.trackable = !terminalOnly.length && !command;
  // The app's list or this computer's backend says where an Agent runs now,
  // so an Agent of a named backend follows no successor.
  const following = { registry, opts, findSuccessor: named ? undefined : findSuccessor };
  // An Agent that rests in its terminal is woken by its backend for a message.
  // What only a running terminal takes wakes nothing.
  const message = text;
  const wakes = opts.enter && !command && opts.windowLabel === undefined && opts.idempotencyKey === undefined;
  const resting = async (asleep, asleepOn) => {
    if (!wakes) return null;
    requireInputSize(inbox ? message : `${header} ${message}`);
    const input = await sendToRestingAgent(asleep, { title: header, text: message, followPrompt: track && !replaceKey,
      ...(inbox ? { track: ({ sessionId, workspaceId }) =>
        sendTracked(sessionId, message, { ...opts, workspace: workspaceId }, backend) } : {}) }, { backend: asleepOn, requestBackend });
    if (input && inbox) process.stderr.write(`${agentDisplayName(asleep)} was resting; Dure woke it for this message.\n`);
    return input;
  };
  if (typeof agent !== "string" && agent.dormant && !agent.chat) {
    const input = await resting(agent, backend);
    if (!input) throw restingRefusal(agent, backend);
    await afterSending();
    printDelivery(agent, input, opts);
    return;
  }
  if (inbox) {
    const input = await followingSuccessor(agent, {
      first: () => sendTracked(agent, text, opts, backend),
      // A tracked message stays a durable message with its tracking file.
      successor: (current) => sendTracked(current.sessionId, text, { ...opts, workspace: current.workspaceId }, backend),
      resting,
    }, following);
    await afterSending();
    printDelivery(typeof agent === "string" ? { name: agent } : agent, input, opts);
    return;
  }
  // Terminal and chat input have no title, so the header leads the text. It
  // counts toward the bound a Host enforces on one paste.
  if (!command) text = `${header} ${text}`;
  requireInputSize(text);
  // A command its provider would read as text, or drop now, is refused before
  // it is written (provider-command.mjs). The turn doesn't matter to one left
  // at the prompt (--no-enter), which runs later, and with a key the app may
  // hold the receipt of an earlier send, whose command can be the turn that
  // runs now.
  const commandMayRun = async (binding) => {
    if (!command || !binding) return;
    const now = opts.enter && opts.idempotencyKey === undefined;
    if (!now && agent.provider === undefined && commandRunsInEveryTerminal(text)) return;
    const runsOn = remote ? backend : null;
    const session = await readSession(binding, runsOn);
    const refusal = terminalCommandTextRefusal(text, promptProvider(session) ?? agent.provider) ??
      (now ? terminalCommandRefusal(command, session, (sessionId) => commandOn(["wait", sessionId], runsOn)) : undefined);
    if (refusal) throw refusal;
  };
  const sendToSession = async (sessionId, input, options) => {
    await commandMayRun({ sessionId, workspaceId: options.workspace });
    return sendExactSession(sessionId, input, options);
  };
  // A submitted Chat message always uses the conversation's input ID.
  // Switching to the app broker on a retry could deliver the message twice.
  if (found || (agent.chat && opts.enter)) {
    const sent = await sendThroughBackend(agent, text, { ...opts, track: tracked }, {
      backend, requestBackend, sendExactSession: sendToSession, environment,
    });
    if (sent.refusal) throw sent.refusal;
    await afterSending();
    printDelivery(sent.agent, sent.input, opts);
    return;
  }
  const input = await followingSuccessor(agent, {
    first: async () => {
      // A Chat's draft is edited in the app, not pasted into a terminal.
      if (!agent.chat) await commandMayRun(agent.runtimeBinding);
      return send(registry, agent, text, opts.enter, opts.windowLabel, opts.idempotencyKey, opts.draftGuard);
    },
    // The exact-Session path derives the input fence from the successor
    // itself. Direct input never used the app window label.
    successor: (current) => sendToSession(current.sessionId, text, {
      ...opts, workspace: current.workspaceId, windowLabel: undefined,
    }),
    resting,
  }, following);
  await afterSending();
  printDelivery(agent, input, opts);
}

/** Refuses input over the bound on one input, as it goes out. */
function requireInputSize(text) {
  if (Buffer.byteLength(text, "utf8") > MAX_TEXT_INPUT_BYTES) {
    throw invalidSendArguments("Input text with its dure send header exceeds 64 KiB. Nothing was sent.");
  }
}

/** `text` ending with the line that says how to answer its sender (`route`,
 * answerRoute), as long as what goes out (`outgoing`) keeps within the bound
 * on one input with it; and what the sender is told of a line left out. */
function withAnswerLine(text, { line, unsaid }, outgoing) {
  if (!line) return { text, unsaid };
  const answered = `${text}\n\n${line}`;
  return Buffer.byteLength(outgoing(answered), "utf8") <= MAX_TEXT_INPUT_BYTES
    ? { text: answered }
    : { text, unsaid: `The message leaves out how to answer it, which would take it over 64 KiB: "${line}"` };
}

/** Whether `backend` is not this computer's own: its profile reaches it
 * other than locally (over SSH). */
function elsewhere(backend) {
  return backend?.profile !== undefined && backend.profile.transport?.kind !== "local";
}

/** Flags a message to a computer has no use for: it is always durable, its
 * sender is the agent this runs in, and no terminal is involved. */
const NOT_FOR_CLIENT = ["--track", "--from", "--replaces", "--workspace", "--backend", "--no-enter",
  "--draft-wait", "--ignore-draft", "--window-label", "--idempotency-key", "--deadline-ms"];

/** `dure send --to-client --status ENTRY_ID [--json]`: reads, and sends nothing. */
async function runMessageStatus(args, { targetBackend, fail, readStatus = messageStatus }) {
  if (args.some(isHelpFlag)) return printSendHelp();
  const [entryId, ...extra] = args.filter((arg) => arg !== "--json");
  if (!entryId || extra.length > 0) return fail("--to-client --status takes one entry ID, and --json.", 2);
  const json = args.includes("--json");
  let message;
  try {
    message = await readStatus({ entryId, backend: await targetBackend() });
  } catch (error) {
    // Not a send's report: that would say whether sending again is safe.
    if (json) {
      const { code = "dure_send_failed", message: said } = error;
      process.stdout.write(`${JSON.stringify({ schemaVersion: 1, kind: "dure.send.to_client.status", error: { code, message: said } })}\n`);
    }
    return fail(error.message);
  }
  process.stdout.write(formatMessageStatus(message, { json }));
}

/** `dure send --to-client AGENT|--parent|--via PROFILE AGENT_ID [--client ID] <text...>`. */
async function runSendToClient({ toClient, clientId, remaining }, { parseOptions, targetBackend, sendToClient }) {
  const parsed = await fromInput(() => extractSource(remaining));
  const terminator = parsed.remaining.indexOf("--");
  const flags = parsed.remaining.slice(0, terminator < 0 ? undefined : terminator);
  const unsupported = NOT_FOR_CLIENT.filter((flag) => flags.includes(flag));
  if (unsupported.length) {
    throw invalidSendArguments(`--to-client takes no ${unsupported.join(", ")}: the message is always kept for the computer, from the agent this runs in. Nothing was sent.`);
  }
  const opts = parseOptions(parsed.remaining);
  if (asksForUsage(opts, parsed.source, 0, parsed.remaining)) return printSendHelp();
  const text = await inputText(parsed.source, opts.rest);
  if (!text) throw invalidSendArguments("Input text must not be empty");
  // The outbox is this host's own backend's, where a target with no runtime
  // binding is, whichever profile is selected.
  const receipt = await sendToClient({ to: toClient, text, clientId, backend: await targetBackend() });
  process.stdout.write(formatToClient(toClient, receipt, { json: opts.json }));
}
