import { classifyMessageArgs, flagTakenAsMessage, isHelpFlag, misplacedMessageOption } from "./message-arguments.mjs";
import { checkedIdempotencyKey } from "./cli-options.mjs";
import { missingOptionValue } from "./option-value.mjs";
import {
  INVALID_STRUCTURED_PROJECTION, agentDisplayName, listedChatConversation, qualifiedAgentName,
} from "./client-registry.mjs";
import { formatDureSendHeader } from "./contracts/dure-send-header.mjs";
import {
  commandRunsInEveryTerminal, inboxCommandRefusal, promptProvider, providerCommandName, terminalCommandRefusal, terminalCommandTextRefusal,
} from "./provider-command.mjs";
import { MAX_TEXT_INPUT_BYTES, readUtf8Input, readUtf8Stdin } from "./text-input.mjs";
import { QUIET_NEEDS_INBOX, requestWakePolicy, supportsBatch } from "./inbox-wake-policy.mjs";
import { deferredWake, intentionalWake } from "./deferred-wake.mjs";
import { formatDeliveryTimeline, sendTimeline } from "./delivery-timeline.mjs";
import { extractDraftGuard, warnUnguardedDelivery } from "./draft-guard-options.mjs";
import { SendFailure, invalidSendArguments, reportSendFailure, sendTargetUnavailable, unknownSendFlag } from "./send-failure.mjs";
import { followingSuccessor } from "./send-successor.mjs";
import { callerSession } from "./contracts/caller-session.mjs";
import { callerAgent } from "./caller-agent.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { refusedForNow } from "./backend-admission.mjs";
import { appBackendContext, backendProfileQueryContext } from "./backend-query-context.mjs";
import { answerRoute, introduceCaller, keepsClientOutbox, messagesFromBackend } from "./client-introduction.mjs";
import { isSendBackendUnavailable, requireSendBackend } from "./send-backend-refusal.mjs";
import { captureInterruption } from "./process-interrupt.mjs";
import { sendTargetDelivery } from "./send-delivery.mjs";
import { SEND_HELP } from "./send-help.mjs";
import {
  extractToClient, formatMessageStatus, formatToClient, messageStatus, PARENT_PLACEMENT, sendToClient as sendToClientOutbox, sendToLinkedComputer,
} from "./client-outbox-send.mjs";
import {
  sendTargetAgent, commandOn, findListedChatAgent, findUnlistedTarget, restingRefusal, sendThroughBackend, sendToRestingAgent,
} from "./send-unlisted-target.mjs";
import { nameOrShortId } from "./short-id.mjs";
import { sessionCensus, wholeSessionPair } from "./session-pair.mjs";
import { extractQuotes, formatQuoteLines, prepareSendQuotes } from "./quote.mjs";

const MESSAGE_OPTIONS = {
  "--file": 1, "--stdin": 0, "--workspace": 1, "--no-enter": 0, "--draft-wait": 1,
  "--ignore-draft": 0, "--track": 0, "--urgent": 0, "--quiet": 0, "--from": 1, "--replaces": 1, "--quote": 1, "--backend": 1,
  "--json": 0, "--window-label": 1, "--idempotency-key": 1, "--help": 0, "-h": 0,
};
export const SEND_OPTIONS = { ...MESSAGE_OPTIONS, "--to-client": 0, "--parent": 0, "--via": 1, "--client": 1, "--wait-for-room": 1 };
export const SEND_INPUT_OPTIONS = { ...MESSAGE_OPTIONS, "--deadline-ms": 1 };
export const CLIENT_STATUS = "--status";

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
  const diagnostic = input?.receipt?.kind === "durable_message"
    ? deferredWake(input.receipt.deliveries, { limitResetsAtMs: input.limitResetsAtMs, name: agent.name ?? receiptName(agent), batchMs: input.batchMs })
    : input?.diagnostic;
  const timeline = sendTimeline(input);
  if (opts.json) {
    return `${JSON.stringify({
      apiVersion: "dure.send/v1", ok: !input.exitCode || (input.exitCode === 124 && input.firstPrompt?.state === "held"),
      target: { agentId: agent.id, sessionId: input.sessionId, workspaceId: input.workspaceId },
      receipt: input.receipt,
      timeline,
      ...(opts.quotes?.length ? { quotes: opts.quotes } : {}),
      ...(input.firstPrompt ? { firstPrompt: input.firstPrompt } : {}),
      ...(diagnostic ? { diagnostic } : {}),
    })}\n`;
  }
  if (input?.receipt?.kind === "durable_message") {
    const separator = intentionalWake(diagnostic?.wakeReasonCode) ? " " : "\n";
    const statusLine = diagnostic
      ? `${diagnostic.message}\n`
      : timeline.wake.state === "triggered"
        ? `Timeline: ${formatDeliveryTimeline(timeline)}\n`
        : "";
    return `Message accepted.${separator}${statusLine}Track: dure wait --message ${JSON.stringify(input.receipt.receiptPath)} --json\n`;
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
  const reason = `${name} takes dure send only through its durable inbox` + (chat ? ", as chosen when its Run started" : "");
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

const printSendHelp = () => void process.stdout.write(SEND_HELP);

export async function runSendCommand(args, dependencies) {
  let missing;
  try {
    if (args[0] === "--to-client" && args[1] === CLIENT_STATUS) return await runMessageStatus(args.slice(2), dependencies);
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
    const fail = Number.isInteger(error?.exitCode) ? (message) => dependencies.fail(message, error.exitCode) : dependencies.fail;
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
      throw misusedOption(unknownSendFlag(flag, Object.keys(SEND_OPTIONS), leadingPositionals > 0));
    }
    throw misusedOption(`${flag} reads as an option, not a message. To send it as the message, put it after --. Nothing was sent.`);
  }
  // The shared parser also consumes other commands' flags and their values.
  // Client routing is already removed. Exact Session lookup takes --deadline-ms before --.
  const options = SEND_INPUT_OPTIONS;
  const { outcome, token } = classifyMessageArgs(args, { options, leadingPositionals, rejectUnknown: true });
  if (token === "--parent") throw misusedOption(PARENT_PLACEMENT);
  if (outcome === "unknown") throw misusedOption(unknownSendFlag(token, Object.keys(options), leadingPositionals > 0));
  // Backend, workspace and idempotency key have specific delivery refusals below.
  if (opts.missingValue === "--window-label" || opts.missingValue === "--deadline-ms") {
    throw invalidSendArguments(missingOptionValue(opts.missingValue));
  }
  return false;
}

/** `args` without a message to a computer's own flags, when it is one. */
function ownOptions(args) {
  try {
    return extractToClient(args).remaining;
  } catch {
    if (args[0] !== "--to-client") return args;
    const literal = args.indexOf("--");
    const head = (literal < 0 ? args : args.slice(0, literal))
      .filter((arg) => arg !== "--to-client" && arg !== "--parent");
    return literal < 0 ? head : [...head, ...args.slice(literal)];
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
  listBackends, identify, introduce = introduceCaller, messagesFrom = messagesFromBackend, callerBackend,
  ownBackend = appBackendContext, signal,
}, onMissing) {
  const target = await fromInput(() => extractToClient(args));
  if (target.toClient !== undefined) {
    return runSendToClient(target, { parseOptions, targetBackend, sendToClient, requestBackend, environment, signal });
  }
  const beforeLiteral = target.remaining.indexOf("--");
  const head = beforeLiteral < 0 ? target.remaining : target.remaining.slice(0, beforeLiteral);
  if (head.includes("--wait-for-room")) {
    throw invalidSendArguments("--wait-for-room applies only to --to-client. Nothing was sent.");
  }
  const { quotes: quoteRefs, remaining: unquoted } = await fromInput(() => extractQuotes(target.remaining));
  const { sender, replaceKey, remaining: unattributed } = await fromInput(() => extractSender(unquoted));
  const { source, remaining: unsourced } = await fromInput(() => extractSource(unattributed));
  const guard = await fromInput(() => extractDraftGuard(unsourced));
  const remaining = guard.remaining;
  const terminator = remaining.indexOf("--");
  const flags = remaining.slice(0, terminator < 0 ? remaining.length : terminator);
  if (flags.includes("--urgent") && flags.includes("--quiet")) {
    throw invalidSendArguments("--urgent and --quiet are mutually exclusive.");
  }
  const urgency = flags.includes("--urgent") ? "urgent" : flags.includes("--quiet") ? "quiet" : undefined;
  const track = flags.includes("--track") || urgency !== undefined;
  const opts = parseOptions(remaining.filter((arg, index) =>
    index >= flags.length || !["--track", "--urgent", "--quiet"].includes(arg)));
  if (urgency) opts.wakeUrgency = urgency;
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
      listBackends: listBackends ? () => listBackends(environment) : undefined,
    });
    if (!opts.workspace && (found.notAgent || found.refusal?.code === "dure_send_target_not_found")) {
      onMissing({ backend: lookupBackend, requestBackend, environment: caller, registry,
        backendSpecified: opts.backendSpecified, target: listed, source });
    }
    // An Agent ID or its beginning that names nothing here may name the agent
    // of the computer whose message came here, as its answer line does (#2924).
    const plain = !tracked && !opts.workspace && sender === undefined && replaceKey === undefined && !quoteRefs.length && !terminalOnly.length;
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
  opts.recipientName = typeof agent === "string" ? agent : agent.name ?? receiptName(agent);
  if (urgency && agent.chat) throw invalidSendArguments(`--${urgency} needs a durable inbox and this agent uses Chat.`);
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
  // --to-client reaches it, when it may.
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
  if (command && quoteRefs.length > 0) {
    throw invalidSendArguments("--quote cannot be attached to a provider command such as /compact; it is sent exactly as written. Nothing was sent.");
  }
  if (quoteRefs.length > 0) {
    requireInputSize(text);
    let quoteIds;
    try {
      quoteIds = await prepareSendQuotes({ refs: quoteRefs, backend, remote, requestBackend, environment });
    } catch (error) {
      throw new SendFailure(error?.code ?? "dure_send_quote_failed", error.message);
    }
    opts.quotes = quoteIds;
    const quoteBlock = formatQuoteLines(quoteIds);
    text = `${text}\n\n${quoteBlock}`;
    if (inbox) requireInputSize(text);
  }
  // An inbox message carries the header as its title and keeps its body
  // exact, but for the line that says how to answer an agent of this
  // computer from that backend; a provider command goes without either, and
  // names no sender there.
  const caller = !command && await callerAgent({
    loadRegistry: named ? loadRegistry : () => registry, environment, callerBackend, requestBackend,
    asClient: remote && keepsClientOutbox(backend), identify, deadlineMs: Number(opts.deadlineMs ?? Infinity),
  });
  const client = caller?.client;
  const header = command ? undefined : formatDureSendHeader({
    agentName: client ? `${client.agentId} on client ${client.clientId}`
      : caller.agents.length === 1 ? agentDisplayName(caller.agents[0]) : undefined,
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
    if (inbox && urgency !== "urgent" && supportsBatch(asleepOn)) {
      const { wakePolicy } = await requestWakePolicy({ backend: asleepOn, requestBackend, agentId: asleep.id });
      if (urgency === "quiet" || wakePolicy?.batchMs) {
        if (!wakePolicy?.restingSession) throw sendTargetUnavailable(urgency === "quiet"
          ? QUIET_NEEDS_INBOX
          : "The agent’s resting inbox is unavailable. Nothing was sent.");
        const { sessionId, workspaceId } = wakePolicy.restingSession;
        return sendTracked(sessionId, message, { ...opts, workspace: workspaceId, restingAgentId: asleep.id,
          restingSession: wakePolicy.restingSession }, asleepOn);
      }
    }
    if (urgency && !supportsBatch(asleepOn)) throw sendTargetUnavailable("Update the backend to choose how a message wakes this agent.");
    const input = await sendToRestingAgent(asleep, { title: header, text: message, followPrompt: track && !replaceKey && !urgency,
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
const NOT_FOR_CLIENT = ["--track", "--urgent", "--quiet", "--from", "--replaces", "--workspace", "--backend", "--no-enter",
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

/** `dure send --to-client AGENT|--parent|--via PROFILE AGENT_ID [--client ID] [--wait-for-room DURATION] [--quote REF]... <text...>`. */
async function runSendToClient({ toClient, clientId, waitForRoom, remaining }, {
  parseOptions, targetBackend, sendToClient, requestBackend = performBackendProfileRequest, environment = process.env, signal,
}) {
  const { quotes: quoteRefs, remaining: unquoted } = await fromInput(() => extractQuotes(remaining));
  const parsed = await fromInput(() => extractSource(unquoted));
  const terminator = parsed.remaining.indexOf("--");
  const flags = parsed.remaining.slice(0, terminator < 0 ? undefined : terminator);
  const unsupported = NOT_FOR_CLIENT.filter((flag) => flags.includes(flag));
  if (unsupported.length) {
    throw invalidSendArguments(`--to-client takes no ${unsupported.join(", ")}: the message is always kept for the computer, from the agent this runs in. Nothing was sent.`);
  }
  const opts = parseOptions(parsed.remaining);
  if (asksForUsage(opts, parsed.source, 0, parsed.remaining)) return printSendHelp();
  let text = await inputText(parsed.source, opts.rest);
  if (!text) throw invalidSendArguments("Input text must not be empty");
  if (quoteRefs.length > 0 && providerCommandName(text)) {
    throw invalidSendArguments("--quote cannot be attached to a provider command such as /compact; it is sent exactly as written. Nothing was sent.");
  }
  if (quoteRefs.length > 0 && Buffer.byteLength(text, "utf8") > 16 * 1024) {
    throw invalidSendArguments("Input text exceeds 16 KiB. Nothing was sent.");
  }
  // The outbox is this host's own backend's, where a target with no runtime
  // binding is, whichever profile is selected.
  const backend = await targetBackend();
  let quoteIds = [];
  if (quoteRefs.length > 0) {
    try {
      quoteIds = await prepareSendQuotes({ refs: quoteRefs, backend, remote: false, requestBackend, environment });
    } catch (error) {
      throw new SendFailure(error?.code ?? "dure_send_quote_failed", error.message);
    }
    text = `${text}\n\n${formatQuoteLines(quoteIds, { crossBackend: true })}`;
    if (Buffer.byteLength(text, "utf8") > 16 * 1024) {
      throw invalidSendArguments("Input text with its verifiable quote reference exceeds 16 KiB. Nothing was sent.");
    }
  }
  const interruption = waitForRoom !== undefined && signal === undefined ? captureInterruption({ takesBack: true }) : undefined;
  const activeSignal = signal ?? interruption?.signal;
  let receipt;
  try {
    receipt = await sendToClient({
      to: toClient, text, clientId, backend,
      ...(waitForRoom === undefined ? {} : { waitForRoom }),
      ...(activeSignal === undefined ? {} : { signal: activeSignal }),
    });
  } finally {
    interruption?.dispose();
  }
  process.stdout.write(formatToClient(toClient, receipt, { json: opts.json, quotes: quoteIds }));
}
