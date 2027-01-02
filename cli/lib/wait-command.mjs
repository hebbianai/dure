import { askingFirstPrompt, firstPromptAnswer, firstPromptLines } from "./run-first-prompt.mjs";
import { gateGuidance, launchEvidence, stoppedAtStartupGate } from "./run-startup-gate.mjs";
import { deferredWake, intentionalWake } from "./deferred-wake.mjs";
import { chatMessageTimeline, formatDeliveryTimeline, trackedMessageTimeline } from "./delivery-timeline.mjs";
import { parseUnreadLimit } from "./wait-duration.mjs";
import { ageText } from "./age-text.mjs";
import { CHAT_INPUT_TRACKING, MESSAGE_NOT_STORED, queryTrackedMessage, readMessageTracking } from "./tracked-message.mjs";
import { chatInputObserver, chatInputOutcome } from "./chat-input-tracking.mjs";
import { parseArgs } from "node:util";
import { setTimeout as sleep } from "node:timers/promises";
import { agentPlacement, backendProfileId } from "./client-registry.mjs";
import {
  backendObservesRunConversations,
  collectAgentSpawnQuery,
  readRunConversation,
} from "./agent-spawn-query.mjs";
import { sessionChatAgent } from "./session-chat-runtime.mjs";
import { collectSessionQuery } from "./session-query.mjs";
import { boundedString, decimal, sameGeneration } from "./session-runtime-projection.mjs";
import { readDelegatedWorkflow } from "./workflow-completion.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { CommandExit } from "./process-exit.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { locateAgent } from "./agent-current-session.mjs";
import { listedTerminal } from "./agent-terminal.mjs";
import { listedAgentBackend, requestWithin } from "./backend-query-context.mjs";
import { agentRuntimeChatBinding, agentRuntimeTerminalSession } from "./contracts/agent-runtime.mjs";
import { listedNow } from "./listed-agent-names.mjs";
import { chooseLiveAgent } from "./live-agent-choice.mjs";
import { ambiguousSelectionText, inspectAgentRuntime, listRunRecords, selectRunRecord } from "./run-agent-selection.mjs";
import { callerParent, registryParent } from "./run-parent.mjs";
import { sessionCensus, wholeSessionPair } from "./session-pair.mjs";
import { childrenObserver, unfinishedLaunch } from "./run-children.mjs";
import { parseChildrenCursor } from "./children-cursor.mjs";
import { CHILDREN_WAIT_MODES, childrenCondition } from "./children-wait.mjs";
import { shortForm, shortIds, wholeSessionId } from "./short-id.mjs";

const WAIT_HELP = `dure wait — Observe one completion condition without controlling its target

  dure wait <agent-or-session> [--workspace ID] [--after-turn N --terminal-epoch ID]
  dure wait SESSION --workspace ID --first-prompt EPOCH
  dure wait --message RECEIPT_PATH [--until observed|acknowledged|turn_started] [--unread-limit DURATION]
  dure wait --operation-id ID
  dure wait --task ID --dispatch ID --generation N
  dure wait --children next|any|all [--after CURSOR] [<parent-agent-or-session> [--workspace ID]]

Options: --backend ID, --timeout SECONDS (default 600), --deadline-ms N (default 2500), --json
--timeout 0 observes once and reports the current state without waiting: exit 0
when the condition already holds, otherwise 124 with the observation.

Response: waits for the next Host-reported completed-turn count after the initial
snapshot. For a fast response or resuming a wait, use --after-turn and --terminal-epoch
from an earlier 'dure inspect <session> --workspace ID --json'
(session.runtime.agentRuntimeState.turnCompletedCount and
session.runtime.generation.terminalEpoch) or wait result.
Names resolve once, to the agent that runs now. A session ID works alone, whole or
shortened as dure ls prints it; with --workspace it needs no app registry.
One a chat-runtime agent runs in waits for that agent, as its Agent ID does.
An agent with no terminal Session in the app's list, or any agent without the app,
is found by its Run record (Agent ID or name) on --backend or else the default
backend: a chat-runtime agent completes when its conversation records
its next finished turn, and a terminal agent is read through the Session it runs
in now. This needs a backend with agent_spawn.conversation_observation.v1.
Rehosting changes the target generation and cannot complete the old wait.
Response end does not prove a particular prompt was accepted or a task succeeded.

--first-prompt follows just the held message. Unknown means nobody can say whether it arrived.
Operation: reads the same dure run/spawn request. A completed turn after a second
send counts as success even if the original prompt was lost. Never retries execution.
Message: reads the private tracking file from 'dure send --track'. Default: inbox observed.
With --timeout 0 it reads the receipt once and prints the delivery timeline:
queued, woke (or wake waiting/held/uncertain/pending), and read (or unread age).
With --unread-limit DURATION (such as 15m or 1h, up to 24h), exits 1 with
wait_message_unread_overdue once the message stays unread past that limit.
A message the backend never stored fails with wait_message_not_stored; send it again.
A Chat agent's tracked message is its conversation input: observed and turn_started
both mean a turn took it up: the provider said it started it, its turn completed, or the
provider has had it for a few seconds without saying it holds it (diagnostic says when it
is queued or held). It fails with wait_message_dropped when the queue or the provider
dropped it; a turn that ended failed first leaves it unknown (wait_message_turn_ended).
If the agent needs a sign-in or a restart failed and needs Resume, the result is
unknown (wait_response_attention_required). The message stays queued. Do not resend it.
It is never acknowledged.
Turn started proves the wake prompt began a provider turn, not inbox read or comprehension.
Unsupported or unavailable provider evidence remains unknown; no messages are resent.
Task: reads the exact delegated task/dispatch generation completed by 'dure workflow done'.
Children: waits for the Runs this agent started (recorded by dure run as their parent).
Without a parent argument, the parent is the agent running this command: its terminal,
or the Chat agent whose tool shell runs it.
A child is settled when it finished a turn and is idle, exited, needs input or approval,
or its launch failed or stopped short. next returns when a child
reaches an outcome the wait hasn't seen: a finished turn, question, approval, error or
exit. Pass observation.cursor to next --after CURSOR to include outcomes between
calls. Resume large cursors in the same Dure home with a writable private cache.
Use any for a one-time wait. It returns immediately if a child is already settled.
Use all to wait for every child.
A backend that names outcomes (outcomeId) tells a second question in one turn
from the first; with an older one a child counts again once the wait saw it working.
Exit 1 when a child the wait returns for needs action. A backend with
agent_spawn.children.v1 says where each child stands, by the rule its result Messages use.
On an older backend each child is read here, a chat-runtime child through its conversation
with agent_spawn.conversation_observation.v1 and otherwise as unobservable.

JSON is one dure.wait/v1 result with the target, observation and outcome.
Unknown response results include exact inspect/resume argv in nextAction;
diagnostic distinguishes a failed Host probe from a missing response observer.
Exit: 0 condition met; 1 reported failure/action required; 2 unknown/invalid;
124 observation deadline (target outcome unknown); 130 observer interrupted.
Timeout and interruption do not stop the Agent. Repeat the exact target to resume.
`;

function invalid(message) {
  throw Object.assign(new Error(message), { code: "wait_arguments_invalid" });
}

/** Each thing a wait can wait for, as it is written. */
const WAIT_FORMS = {
  response: "dure wait AGENT", first_prompt: "dure wait SESSION --workspace ID --first-prompt EPOCH",
  message: "dure wait --message RECEIPT_PATH", run: "dure wait --operation-id ID",
  task: "dure wait --task ID --dispatch ID --generation N", children: "dure wait --children next|any|all",
};
const WAIT_TARGET_OPTIONS = ["first-prompt", "children", "message", "operation-id", "task"];

/** What is wrong with the choice of what to wait for, or null. `stray` are
 * the options given that the chosen form doesn't take. */
function waitTargetProblem(subject, stray, positionals, selectedFields) {
  const form = WAIT_FORMS[subject];
  if (stray.length > 0) {
    const targets = WAIT_TARGET_OPTIONS.filter((key) => stray.includes(key) || selectedFields[subject][0] === key || (subject === "first_prompt" && key === "first-prompt"));
    if (targets.length > 1) return `A wait has one target: give one of ${targets.map((key) => `--${key}`).join(", ")}.`;
    const owners = Object.keys(selectedFields).filter((owner) => selectedFields[owner].includes(stray[0]) || (owner === "message" && (stray[0] === "until" || stray[0] === "unread-limit")));
    return `--${stray[0]} goes with ${owners.map((owner) => WAIT_FORMS[owner]).join(" or ")}, not with ${form}.`;
  }
  if (subject === "children") return positionals.length > 1 ? "dure wait --children takes one parent at most." : null;
  if (subject === "response") {
    if (positionals.length === 0) return "Say what to wait for: an agent's name or ID, or --message, --children, --operation-id or --task. See dure wait --help.";
    return positionals.length > 1 ? `dure wait takes one agent or session, not ${positionals.length}.` : null;
  }
  if (subject === "first_prompt") return positionals.length === 1 ? null : `--first-prompt needs one Session ID: ${form}.`;
  return positionals.length === 0 ? null
    : `${form} takes no agent${subject === "message" ? ": the tracking file names it" : ""}. Leave out ${JSON.stringify(positionals[0])}.`;
}

export function parseWaitArguments(args) {
  const { values, positionals } = parseArgs({
    args, allowPositionals: true,
    options: {
      message: { type: "string" }, until: { type: "string" }, "unread-limit": { type: "string" }, children: { type: "string" }, after: { type: "string" },
      "operation-id": { type: "string" }, task: { type: "string" }, dispatch: { type: "string" },
      generation: { type: "string" }, workspace: { type: "string" }, backend: { type: "string" },
      "first-prompt": { type: "string" }, "after-turn": { type: "string" }, "terminal-epoch": { type: "string" },
      timeout: { type: "string", default: "600" }, "deadline-ms": { type: "string", default: "2500" },
      json: { type: "boolean" }, help: { type: "boolean", short: "h" },
    },
  });
  if (values.help) return { help: true };
  const subject = values["first-prompt"] !== undefined ? "first_prompt" : values.children !== undefined ? "children" : values.message !== undefined ? "message" : values["operation-id"] !== undefined ? "run" : values.task !== undefined ? "task" : "response";
  const selectedFields = {
    first_prompt: ["workspace", "first-prompt"], message: ["message"], run: ["operation-id"], task: ["task", "dispatch", "generation"],
    response: ["workspace", "after-turn", "terminal-epoch"], children: ["children", "workspace", "after"],
  };
  const allowed = new Set([...selectedFields[subject], "backend", "timeout", "deadline-ms", "json", ...(subject === "message" ? ["until", "unread-limit"] : [])]);
  const target = waitTargetProblem(subject, Object.keys(values).filter((key) => !allowed.has(key)), positionals, selectedFields);
  if (target) invalid(target);
  if (subject === "children" && (!CHILDREN_WAIT_MODES.includes(values.children) ||
      (positionals[0] !== undefined && !boundedString(positionals[0])) ||
      (values.workspace !== undefined && (positionals[0] === undefined || !boundedString(values.workspace))))) invalid("Use --children next, any or all; --workspace needs a parent Session ID.");
  const childrenAfter = values.after === undefined ? undefined : parseChildrenCursor(values.after);
  if (childrenAfter === null || (childrenAfter && values.children !== "next")) invalid("--after takes observation.cursor from an earlier --children result, with --children next.");
  if (!["response", "message", "children"].includes(subject) && selectedFields[subject].some((key) => !boundedString(values[key]))) invalid("The exact wait target is incomplete.");
  if (subject === "first_prompt" && !boundedString(positionals[0])) invalid("A first prompt needs its Session ID.");
  if (subject === "response" && (!boundedString(positionals[0]) ||
      ((values["after-turn"] === undefined) !== (values["terminal-epoch"] === undefined)) ||
      (values["after-turn"] !== undefined && (!decimal(values["after-turn"]) || !boundedString(values["terminal-epoch"]))) ||
      (values.workspace !== undefined && !boundedString(values.workspace)))) invalid("Use an exact target; --after-turn and --terminal-epoch must be supplied together.");
  if (subject === "message" && (typeof values.message !== "string" || values.message.length === 0 || values.message.length > 4096)) invalid("Message receipt path is invalid");
  if (subject === "message" && values.until !== undefined && !["observed", "acknowledged", "turn_started"].includes(values.until)) invalid("Unknown message condition");
  let unreadLimit;
  if (subject === "message" && values["unread-limit"] !== undefined) {
    try {
      unreadLimit = parseUnreadLimit(values["unread-limit"]);
    } catch (error) {
      invalid(error.message);
    }
  }
  // Seconds as digits, so a blank or signed value never reads as 0.
  const timeoutMs = /^\d+(?:\.\d+)?$/u.test(values.timeout) ? Number(values.timeout) * 1000 : NaN;
  const deadlineMs = Number(values["deadline-ms"]);
  if (!Number.isSafeInteger(timeoutMs) || timeoutMs > 86400000 ||
      !Number.isSafeInteger(deadlineMs) || deadlineMs < 1 || deadlineMs > 10000) invalid("Use a timeout of 0–86400 seconds and a request deadline of 1–10000 ms.");
  if (subject === "task" && (!/^[1-9][0-9]*$/u.test(values.generation) || !Number.isSafeInteger(Number(values.generation)))) invalid("Task generation must be a positive integer.");
  return {
    messagePath: values.message, until: values.until ?? "observed", unreadLimit, childrenMode: values.children, childrenAfter,
    subject, query: positionals[0], workspaceId: values.workspace,
    operationId: values["operation-id"], taskId: values.task, dispatchId: values.dispatch,
    generation: values.generation === undefined ? undefined : Number(values.generation),
    afterTurn: values["after-turn"], terminalEpoch: values["terminal-epoch"] ?? values["first-prompt"],
    backend: values.backend, backendSpecified: values.backend !== undefined,
    timeoutMs, deadlineMs, json: values.json === true,
  };
}

/** A backend's refusal to list its Run records, with its own code. */
const runsUnavailable = (error) => Object.assign(
  new Error(error.message ?? "The backend's Run records are unavailable."), { code: error.code });

/** The Run record of the agent a selector names, or undefined when none does.
 * The beginning of an Agent or operation ID selects too, and of several Runs
 * of one name the one whose Agent runs now (selectRunRecord). */
async function agentRun(selector, { backend, listRuns, deadlineMs, environment, requestBackend = performBackendProfileRequest }) {
  const listed = await listRuns({ backend, selector, deadlineMs });
  if (listed.error) throw runsUnavailable(listed.error);
  const selected = await selectRunRecord({ page: listed.page, selector, backend,
    requestBackend, live: { environment }, retry: (agentId) => ["wait", agentId],
    listAfter: (cursor) => listRuns({ backend, cursor, deadlineMs }) });
  // Reading the page a beginning selects on can fail as the first read can.
  if (selected.error && !selected.error.candidates) throw runsUnavailable(selected.error);
  if (selected.error) invalid(ambiguousSelectionText(selected.error));
  return selected.run;
}

/** What a wait reads of the agent a Run record names: its chat conversation,
 * as just read, else the Session its terminal runs in now, or, where the
 * backend can't say, the one its Run started in. No `target` when no Run
 * record names it or the agent has neither now (`run` says which). */
async function runTarget(selector, scope) {
  const { backend, observeRun, deadlineMs, requestBackend = performBackendProfileRequest } = scope;
  const run = await agentRun(selector, scope);
  if (!run) return {};
  const conversation = await observeRun({ backend, operationId: run.operationId, deadlineMs });
  if (conversation) {
    const target = { agentId: run.agentId, operationId: run.operationId };
    // Resolving the agent already saw a snapshot. A turn can finish before the next read.
    if (conversation.state === "observed") pinConversation(target, conversation);
    return { run, conversation, target };
  }
  const { observation } = await inspectAgentRuntime({ backend, requestBackend, deadlineMs }, run.agentId).catch(() => ({}));
  const current = agentRuntimeTerminalSession(observation);
  const session = current ?? run;
  return { run, target: boundedString(session.sessionId) ? { sessionId: session.sessionId, workspaceId: session.workspaceId } : undefined };
}

/** The chat conversation of the agent whose Chat runtime runs in an exact
 * Session, as the backend that runs it says: `{ target, conversation,
 * backend }`. The Session's Host is never told when a chat turn starts or
 * ends, so only the conversation can complete such a wait. `{}` when no Chat
 * runtime runs there or no Run record names its agent; `{ error }` when the
 * backend did not say. The Session's Host is the one to read for both. */
async function sessionConversation(session, { backend, localBackend, findChatAgent, listRuns, observeRun, deadlineMs }) {
  try {
    const chatBackend = backend ?? await localBackend();
    if (!backendObservesRunConversations(chatBackend)) return {};
    const { agentId, error } = await findChatAgent(session, { backend: chatBackend, deadlineMs });
    if (!agentId) return { error };
    const { target, conversation } = await runTarget(agentId, { backend: chatBackend, listRuns, observeRun, deadlineMs });
    return conversation ? { target, conversation, backend: chatBackend } : {};
  } catch (error) {
    return { error };
  }
}

/** The Session an ID names, whole or by its beginning, where it names no
 * agent: `{ sessionId, workspaceId }`, or null when no list shows it. */
async function sessionById(sessionId, { registry, backend, querySession, hmuxCommand, deadlineMs }) {
  if (wholeSessionId(sessionId)) {
    const { session } = await querySession({ action: "show", sessionId, hmuxCommand, backend, deadlineMs });
    return session?.workspaceId ? { sessionId, workspaceId: session.workspaceId } : null;
  }
  if (!shortForm(sessionId)) return null;
  const pair = await wholeSessionPair({ sessionId, alone: true, registry,
    list: (keep) => sessionCensus(keep, { backend, collect: querySession }) });
  if (pair.error) invalid(pair.error.message);
  return pair.workspaceId ? pair : null;
}

/** What a response wait reads: the agent's terminal Session, or the chat
 * conversation of an agent a Run started. An explicit Session or the app's
 * Agent list names a Session, for a listed agent the one it runs in now;
 * otherwise the Run record from `readRuns()` names the agent and the runtime
 * it runs on now. A Session named by its ID alone is `exact`. */
async function responseTarget(options, { registry, backend, readRuns, listRuns, observeRun, environment, querySession,
  hmuxCommand, agentBackend, requestBackend }) {
  if (options.workspaceId) {
    // A Session and workspace as `dure ls` shows them, by their beginnings.
    const pair = await wholeSessionPair({ sessionId: options.query, workspaceId: options.workspaceId,
      list: (keep) => sessionCensus(keep, { backend, collect: querySession }) });
    if (pair.error) invalid(pair.error.message);
    return pair;
  }
  const registryAvailable = registry?.state === "available";
  // Each wait it suggests names the backend the list places its Agent on, as
  // the binding check below requires, unless that is this wait's default.
  const retry = (agentId) => {
    const placed = agentPlacement(registry?.agents?.find((entry) => entry.id === agentId) ?? {}) ?? backendProfileId(backend);
    return ["wait", agentId, ...(options.backendSpecified || placed !== backendProfileId(backend) ? ["--backend", placed] : [])];
  };
  const { agent, error } = registryAvailable ? await chooseLiveAgent({ selector: options.query, registry, retry,
    callerSessionId: environment.HMUX_SESSION_ID, backendOf: agentBackend, requestBackend }) : {};
  if (error) invalid(ambiguousSelectionText(error));
  if (agent && boundedString(agent.runtimeBinding?.sessionId) && boundedString(agent.runtimeBinding.workspaceId)) {
    if (agentPlacement(agent) !== backendProfileId(backend)) {
      invalid("Select the binding's exact backend with --backend, or use an explicit session ID and --workspace.");
    }
    return listedTerminal(agent, { resolveBackend: agentBackend, requestBackend, deadlineMs: options.deadlineMs });
  }
  const runs = await readRuns();
  const searched = backendObservesRunConversations(runs);
  const scope = { backend: runs, listRuns, observeRun, deadlineMs: options.deadlineMs, environment, requestBackend };
  let { run, target } = searched ? await runTarget(agent?.id ?? options.query, scope) : {};
  if (searched && !run) {
    // project/name, and an agent no Run started, are the selection's to find.
    const located = await locateAgent({ selector: agent?.id ?? options.query, backend: runs, environment, retry,
      requestBackend,
    }).catch(() => ({}));
    if (located.error?.candidates) invalid(ambiguousSelectionText(located.error));
    if (located.session) target = located.session;
    else if (located.agent?.operationId) ({ run, target } = await runTarget(located.agent.agentId, scope));
  }
  if (target) return target;
  const session = run || agent ? null
    : await sessionById(options.query, { registry, backend, querySession, hmuxCommand, deadlineMs: options.deadlineMs });
  if (session) return { ...session, exact: true };
  if (!run && !registryAvailable) {
    invalid(searched
      ? `No Run record on backend ${runs.profile.id} matches ${options.query}, and the app's Agent list is unavailable. Select a Run name or an exact Agent ID, or an exact session ID with --workspace.`
      : "The name projection is unavailable or incomplete; use an exact session ID with --workspace.");
  }
  if (!run && !agent) invalid("Select one Agent name, project/name, or exact session ID with --workspace.");
  throw Object.assign(new Error("This Agent has no chat conversation or terminal Session to observe now."), { code: "wait_runtime_unavailable" });
}

async function listRunsWithin({ backend, cursor, selector, deadlineMs }) {
  try {
    return await listRunRecords({
      backend: { ...backend, transportOptions: { ...backend.transportOptions, deadlineMs } },
      requestBackend: performBackendProfileRequest, cursor, selector,
    });
  } catch (error) {
    return { error: { code: error.code ?? "wait_observation_failed", message: error.message } };
  }
}

function pinConversation(target, conversation) {
  target.interactionSessionId = conversation.interactionSessionId;
  target.timelineEpoch = conversation.timelineEpoch;
  target.afterTurnSequence = conversation.turnCompletedSequence;
}

/** A finished turn after the one the wait started from. The position only
 * grows within one conversation timeline. */
function turnAdvanced(sequence, after) {
  return sequence !== null && (after === null || BigInt(sequence) > BigInt(after));
}

/** The agent whose children a wait reads. A name or ID means the agent that
 * runs now: a listed one, or, once `runs` can be read, one its backend finds. */
async function waitParent(options, registry, { runs, environment, agentBackend, requestBackend }) {
  if (options.query === undefined) {
    const caller = callerParent(environment);
    if (!caller) invalid("No parent: run this inside an agent, or name it: dure wait --children all <agent>.");
    return caller;
  }
  if (options.workspaceId !== undefined) return { sessionId: options.query, workspaceId: options.workspaceId };
  const retry = (agentId) => ["wait", "--children", options.childrenMode, agentId, ...(options.backendSpecified ? ["--backend", options.backend] : [])];
  const now = registry?.state === "available"
    ? await listedNow({
      registry,
      selector: options.query,
      ...(options.backendSpecified && runs?.profile ? { backend: runs } : { backendOf: agentBackend }),
      requestBackend,
    })
    : registry;
  const { agent, error } = now?.state === "available" ? await chooseLiveAgent({ selector: options.query, registry: now, retry,
    callerSessionId: environment.HMUX_SESSION_ID, backendOf: agentBackend, requestBackend }) : {};
  if (error) invalid(ambiguousSelectionText(error));
  if (!agent && runs?.profile) {
    const located = await locateAgent({ selector: options.query, backend: runs, requestBackend, environment, retry }).catch(() => ({}));
    if (located.error?.candidates) invalid(ambiguousSelectionText(located.error));
    if (located.session) return located.session;
    if (located.agent && agentRuntimeChatBinding(located.observation)) return { agentId: located.agent.agentId };
  }
  return registryParent(agent?.id ?? options.query, now, runs);
}

const endedHost = error => ["hmux_session_not_found", "hmux_session_exited"].includes(error?.remoteCode ?? error?.code);
const unreadHost = error => !endedHost(error) && (error?.remoteCode ?? error?.code)?.startsWith("hmux_");
const TRANSIENT_OBSERVATION_ERRORS = ["hmux_session_query_timeout", "backend_transport_timeout"];

/** Consume existing query contracts; no screen parsing, runtime writer or retry action.
 * `backend` is the one the command selected: it answers message, run and task
 * waits and reads the Session --workspace or the app's list names, and the
 * children's Sessions. `localBackend()` is the recorded local backend, or
 * null: without a selected one it says which agent's Chat runtime runs in a
 * Session --workspace names, and that agent is then read through it.
 * `runBackend()` gives the backend whose Run records name
 * a parent's children or an agent with no Session in the app's list. A wait
 * resolves it only when it reads them, then reads the agent a Run record names
 * through it and reports it as backendId. */
export async function collectWait(options, {
  registry, backend, hmuxCommand, runBackend = async () => backend, localBackend = async () => null,
  queryMessage, tracking,
  querySession = collectSessionQuery, queryRun = collectAgentSpawnQuery, queryTask = readDelegatedWorkflow,
  findChatAgent = sessionChatAgent, listRuns = listRunsWithin, observeRun = readRunConversation, readChildren, environment = process.env,
  agentBackend = listedAgentBackend, requestBackend: performRequest,
  signal, now = () => performance.now(), wallNow = Date.now, pause = (ms) => sleep(ms, undefined, { signal }),
} = {}) {
  const startedAt = now();
  const { subject } = options;
  // Looking an agent up ends with the wait's own deadline and interruption.
  const requestBackend = requestWithin({ deadlineMs: options.deadlineMs, signal }, performRequest);
  let runs;
  const readRuns = async () => {
    runs ??= await runBackend();
    if (runs?.error) throw runs.error;
    return runs;
  };
  // What this wait reads through: the backend holding Run records once it read them.
  const waitBackend = () => runs ?? backend;
  const watchesConversation = () => subject === "response" && target.agentId !== undefined;
  // Whether the wait names a Session rather than an agent.
  let exact = options.workspaceId !== undefined;
  // Why the backend could not say whether a Chat runtime runs in the Session.
  let chatUnknown;
  // One read of the Session from its Host. The first read of a Session named
  // by its ID also asks whether a Chat runtime runs in it, at the same
  // time, so a terminal's baseline never waits for that answer. A terminal's
  // turn cursor already says what it is.
  const readSession = async (deadlineMs, first) => {
    const { sessionId, workspaceId } = target;
    const [report, chat] = await Promise.all([
      querySession({ action: "show", sessionId, workspaceId, hmuxCommand, backend: waitBackend(), deadlineMs }),
      first && exact && options.terminalEpoch === undefined
        ? sessionConversation({ sessionId, workspaceId }, { backend, localBackend, findChatAgent, listRuns, observeRun, deadlineMs }) : {},
    ]);
    chatUnknown ??= chat.error?.code;
    if (!chat.target) return report;
    ({ target, backend: runs } = chat);
    return { conversation: chat.conversation };
  };
  let observeChildren;
  let judgeChildren;
  // A tracked message to a Chat agent is its conversation input (chat-input-tracking.mjs).
  const chatInput = subject === "message" && tracking.apiVersion === CHAT_INPUT_TRACKING;
  const observeMessage = queryMessage ?? (chatInput ? chatInputObserver(tracking) : queryTrackedMessage);
  let target = subject === "children" ? { mode: options.childrenMode }
    : chatInput ? { agentId: tracking.agentId, interactionSessionId: tracking.interactionSessionId, until: options.until, ...(options.unreadLimit ? { unreadLimitMs: options.unreadLimit.ms } : {}) }
    : subject === "message" ? { interactionId: tracking.query.interactionId, until: options.until, ...(options.unreadLimit ? { unreadLimitMs: options.unreadLimit.ms } : {}) } : subject === "run" ? { operationId: options.operationId }
    : subject === "task" ? { taskId: options.taskId, dispatchId: options.dispatchId, generation: options.generation }
    : { sessionId: options.query, workspaceId: options.workspaceId };
  if (subject === "first_prompt") target.terminalEpoch = options.terminalEpoch;
  let firstPrompt;
  let observation = null;
  let latestRevision = -1n;
  let lastError;
  let diagnostic;
  const result = (state, exitCode, code, message) => ({
    apiVersion: "dure.wait/v1", subject, state, target, ...(firstPrompt ? { firstPrompt } : {}),
    ...(subject === "children" && observation ? observation() : { observation }),
    ...(waitBackend()?.profile ? { backendId: waitBackend().profile.id } : {}),
    durationMs: Math.max(0, Math.round(now() - startedAt)), exitCode,
    ...(diagnostic && state !== "completed" ? { diagnostic } : {}),
    ...(subject === "response" && state !== "completed" && target.workspaceId ? {
      nextAction: {
        kind: "inspect_then_resume",
        inspect: ["dure", "inspect", target.sessionId, "--workspace", target.workspaceId,
          ...(waitBackend()?.profile ? ["--backend", waitBackend().profile.id] : []), "--json"],
        ...(target.afterTurn !== undefined && target.terminalEpoch ? {
          resume: ["dure", "wait", target.sessionId, "--workspace", target.workspaceId,
            "--after-turn", target.afterTurn, "--terminal-epoch", target.terminalEpoch,
            ...(waitBackend()?.profile ? ["--backend", waitBackend().profile.id] : []), "--json"],
        } : {}),
        message: "Inspect the exact Session generation before resuming; do not resend the prompt. A replacement cannot complete this wait.",
      },
    } : {}),
    ...(code ? { error: { code, message, ...(lastError ? { cause: lastError } : {}) } } : {}),
  });
  try {
    // The calling agent's own Session needs no backend to name; report a
    // missing parent before any backend failure.
    if (subject === "children" && options.query === undefined) target = { parent: await waitParent(options, registry, { environment }), ...target };
    if (backend?.error) throw backend.error;
    if (chatInput && options.until === "acknowledged") invalid("A Chat agent's conversation input is never acknowledged; wait for it to be observed, which is when a turn takes it up.");
    if (subject === "children") await readRuns();
    if (subject === "response") {
      ({ exact = exact, ...target } = await responseTarget(options, { registry, backend, readRuns, listRuns, observeRun,
        environment, querySession, hmuxCommand, agentBackend, requestBackend }));
      if (options.afterTurn !== undefined) {
        if (target.agentId !== undefined) invalid("--after-turn and --terminal-epoch resume a terminal Session's wait; this agent runs on the chat runtime.");
        target = { ...target, afterTurn: options.afterTurn, terminalEpoch: options.terminalEpoch };
      }
    }
    if (subject === "children" && !target.parent) target = { parent: await waitParent(options, registry, { runs, environment, agentBackend, requestBackend }), ...target };
    if (subject === "children") {
      observeChildren = childrenObserver({ parent: target.parent, backend: runs, sessionBackend: backend, hmuxCommand,
        read: readChildren, listRuns, observeRun, querySession });
      judgeChildren = childrenCondition(target.mode, options.childrenAfter, environment);
    }
    // The first observation always runs, with a whole request deadline when
    // no time remains: --timeout 0 reports the current state once.
    for (let observations = 0; !signal?.aborted; observations += 1) {
      const remaining = options.timeoutMs - (now() - startedAt);
      if (remaining <= 0 && observations > 0) return result("unknown", 124, "wait_timeout", "Observation deadline reached. Query the same target; its outcome is not inferred and no execution was retried.");
      const deadlineMs = remaining > 0 ? Math.min(options.deadlineMs, Math.ceil(remaining)) : options.deadlineMs;
      if (subject === "children") {
        const observed = await observeChildren(deadlineMs);
        if (signal?.aborted) break;
        if (observed.error) {
          lastError = observed.error;
          if (TRANSIENT_OBSERVATION_ERRORS.includes(lastError.code)) {
            const untilOverdue = subject === "message" && options.unreadLimit && Number.isSafeInteger(observation?.timeline?.queuedAtMs)
        ? Math.max(1, (observation.timeline.queuedAtMs + options.unreadLimit.ms) - wallNow())
        : Infinity;
      await pause(Math.min(500, untilOverdue, Math.max(1, options.timeoutMs - (now() - startedAt))));
            continue;
          }
          return result("unknown", 2, lastError.code, "The parent's Run records are unavailable. Query the same target; nothing was retried.");
        }
        lastError = undefined;
        const states = observed.children;
        if (states.length === 0) {
          return result("unknown", 2, "wait_children_not_found", "No Run records name this agent as their parent. Runs started with --no-parent, by an older Dure, or on another backend are not linked.");
        }
        const judged = judgeChildren(states);
        observation = judged.report;
        if (judged.met) {
          return judged.actionRequired
            ? result("failed", 1, "wait_children_action_required", "A child needs input or approval, or its launch failed or stopped short. See observation.children.")
            : result("completed", 0);
        }
        if (judged.unobservable) {
          return result("unknown", 2, "wait_children_unobservable", "Every child still unsettled can't be observed by dure wait: a chat-runtime child on a backend that can't report its conversation, or a terminal without a response observation. Read it with dure transcript AGENT_ID or dure read.");
        }
        await pause(Math.min(1000, Math.max(1, options.timeoutMs - (now() - startedAt))));
        continue;
      }
      let report;
      let finishedTurn = false;
      const asking = askingFirstPrompt(performRequest);
      const read = { backend, deadlineMs, requestBackend: asking.requestBackend };
      try {
        report = subject === "message" ? await observeMessage({ tracking, backend, hmuxCommand, deadlineMs, signal }) : subject === "run"
          ? await queryRun({ action: "status", ...target, ...read })
          : subject === "task"
            ? await queryTask({ ...target, ...read, requestBackend: performRequest })
            : subject === "first_prompt"
              ? await querySession({ action: "show", sessionId: target.sessionId, workspaceId: target.workspaceId, hmuxCommand, ...read })
            : watchesConversation()
              ? { conversation: await observeRun({ backend: runs, operationId: target.operationId, deadlineMs }) }
              : await readSession(deadlineMs, observations === 0);
        // Older backends report only the receipt. Keep their exact-generation check.
        const launched = subject === "run" && !report.error && launchEvidence(report.receipt)?.session;
        if (launched && !asking.settlement() && !report.settlement && ["let_go", "unknown"].includes((asking.answer() ?? report.firstPrompt)?.state)) {
          const { sessionId, workspaceId } = launched;
          const current = await querySession({ action: "show", sessionId, workspaceId, hmuxCommand, backend, deadlineMs });
          if (TRANSIENT_OBSERVATION_ERRORS.includes(current.error?.code) || unreadHost(current.error)) report = current;
          const host = current.session?.runtime;
          finishedTurn = current.session?.liveness?.exactGeneration && host?.generation &&
            sameGeneration(launched, host.generation) && BigInt(host.agentRuntimeState?.turnCompletedCount ?? 0) > 0n;
        }
      } catch (error) {
        report = { error: { code: error.code ?? "wait_observation_failed", message: error.message } };
      }
      if (signal?.aborted) break;
      lastError = report.error;
      // The backend remembers this answer after the Host is gone, without a Session to read.
      const remembered = subject === "first_prompt" && asking.epoch() === target.terminalEpoch &&
        ["written", "let_go"].includes(asking.answer()?.state);
      if (TRANSIENT_OBSERVATION_ERRORS.includes(lastError?.code) ||
          (["first_prompt", "run", "task"].includes(subject) && !remembered && unreadHost(lastError))) {
        const untilOverdue = subject === "message" && options.unreadLimit && Number.isSafeInteger(observation?.timeline?.queuedAtMs)
        ? Math.max(1, (observation.timeline.queuedAtMs + options.unreadLimit.ms) - wallNow())
        : Infinity;
      await pause(Math.min(500, untilOverdue, Math.max(1, options.timeoutMs - (now() - startedAt))));
        continue;
      }
      if (["first_prompt", "task", "run"].includes(subject)) {
        const runtime = report.session?.runtime;
        const session = report.receipt?.session ?? target;
        const plan = report.receipt?.plan;
        const answer = asking.answer() ?? firstPromptAnswer(report.firstPrompt);
        const current = (asking.settlement() ?? report.settlement)?.state;
        firstPrompt = answer ?? firstPrompt;
        if (finishedTurn || (subject === "run" && current === "turn_completed") ||
            (subject === "task" && report.receipt?.status === "completed")) {
          observation = report.receipt;
          return result("completed", 0);
        }
        if (subject === "first_prompt") {
          const epoch = runtime?.generation?.terminalEpoch ?? asking.epoch();
          if (epoch === target.terminalEpoch && answer) lastError = undefined;
          const currentPrompt = firstPromptAnswer(runtime?.agentRuntimeState?.freshPrompt) ?? firstPrompt;
          const gone = endedHost(lastError) || report.session?.liveness?.state === "exited";
          firstPrompt = (epoch && epoch !== target.terminalEpoch) || (gone && !["written", "let_go"].includes(currentPrompt?.state))
            ? { state: "unknown" } : currentPrompt;
        }
        if (subject === "first_prompt" ? !lastError || firstPrompt?.state === "unknown" : (firstPrompt || current) && report.receipt) {
          observation = report.receipt ?? runtime?.agentRuntimeState ?? null;
          diagnostic = undefined;
          const gate = subject === "run" && firstPrompt?.state === "held" && stoppedAtStartupGate(report.receipt);
          if (gate && !["exited", "stopped"].includes(current))
            return result("unknown", 2, "wait_operation_action_required", gateGuidance({ gate, agentId: plan.agentId, backendProfileId: backend?.profile?.id }));
          if (!firstPrompt || ["working", "unavailable"].includes(current) || (current === "unobservable" && firstPrompt.state !== "unknown")) {
            await pause(Math.min(500, Math.max(1, remaining)));
            continue;
          }
          const lines = firstPromptLines(firstPrompt, {
            name: plan?.request?.agentName ?? session.sessionId, selector: plan?.agentId ?? session.sessionId,
            workspaceId: session.workspaceId, backendId: backend?.profile?.id,
          }).join("\n");
          if (current && !["launch_failed", "unobservable"].includes(current)) {
            if (["stopped", "exited"].includes(current)) return result("unknown", 2, "wait_response_exited", "The agent ended.");
            if (current === "turn_completed") return result("unknown", 2, "wait_task_incomplete", "The worker finished a turn without completing the task.");
            return result("failed", 1, "wait_response_attention_required", `The agent needs attention (${current}).`);
          }
          if (firstPrompt.state === "let_go") return result("failed", 1,
            subject === "task" ? "wait_task_start_failed" : "wait_first_prompt_lost", lines);
          if (firstPrompt.state === "unknown") return result("unknown", 2, "wait_first_prompt_unknown", lines);
          if (firstPrompt.state === "written" && subject !== "task") return result("completed", 0);
          if (firstPrompt.state === "held") {
            diagnostic = { reason: "first_prompt_held", message: lines };
            await pause(Math.min(500, Math.max(1, remaining)));
            continue;
          }
        }
      }
      if (lastError) {
        if (lastError.code === MESSAGE_NOT_STORED) return result("failed", 1, "wait_message_not_stored", lastError.message);
        return result("unknown", 2, lastError.code, "Completion observation is unavailable. Query the same target; no execution or prompt was retried.");
      }
      if (chatInput) {
        const nowMs = wallNow();
        const timeline = chatMessageTimeline(report.receipt, tracking, { nowMs, unreadLimitMs: options.unreadLimit?.ms });
        observation = { ...report.receipt, timeline };
        const judged = chatInputOutcome(observation, tracking);
        diagnostic = judged.diagnostic;
        if (judged.completed) return result("completed", 0);
        if (judged.failed) return result("failed", 1, ...judged.failed);
        if (judged.unknown) return result("unknown", 2, ...judged.unknown);
        if (timeline.overdue) {
          return result("failed", 1, "wait_message_unread_overdue",
            unreadOverdueMessage(tracking.agentId, timeline, options.unreadLimit, nowMs));
        }
      } else if (subject === "message") {
        const nowMs = wallNow();
        const timeline = trackedMessageTimeline(report.receipt, { nowMs, unreadLimitMs: options.unreadLimit?.ms });
        observation = { ...report.receipt, timeline };
        const met = options.until === "turn_started" ? observation.wakeTurnStarted : observation[options.until];
        if (met) return result("completed", 0);
        // Progress wraps each delivery with read times. A read can leave its old wake on the receipt.
        const pending = observation.deliveries?.filter((entry) => entry.observedAtMs == null);
        diagnostic = deferredWake(
          pending?.map((entry) => entry.delivery ?? entry),
          { limitResetsAtMs: observation.limitResetsAtMs, batchMs: observation.batchMs, name: tracking.name, waiting: true },
        ) ?? undefined;
        if (options.until === "turn_started" && observation.runtimeObservation === "generation_changed") return result("unknown", 2, "wait_generation_changed", "Provider evidence belongs to a replaced generation; inbox facts remain queryable.");
        if (timeline.overdue) {
          return result("failed", 1, "wait_message_unread_overdue",
            unreadOverdueMessage(tracking.name, timeline, options.unreadLimit, nowMs));
        }
      } else if (subject === "run") {
        if (!report.receipt) return result("unknown", 2, "wait_operation_not_found", "No receipt was found for this exact execution request.");
        const receipt = report.receipt;
        if (BigInt(receipt.lastSequence) >= latestRevision) {
          latestRevision = BigInt(receipt.lastSequence);
          observation = receipt;
          const launch = unfinishedLaunch({ launchState: receipt.state });
          if (!launch) return result("completed", 0);
          if (launch.state === "launch_failed") return result("failed", 1, receipt.terminalCode, "The execution request reported failure or requires intervention.");
          if (launch.state === "launch_incomplete") return result("unknown", 2, "wait_operation_action_required", "Inspect the existing request's recovery receipt. Waiting never retries execution or prompt delivery.");
        }
      } else if (subject === "task") {
        observation = report.receipt;
        if (observation.status === "start_failed") return result("failed", 1, "wait_task_start_failed", "The delegated task could not start.");
      } else if (watchesConversation()) {
        const { conversation } = report;
        diagnostic = {
          reason: conversation?.state === "observed" ? "awaiting_completed_turn"
            : conversation ? "observation_unavailable" : "conversation_unobserved",
          observedAtDurationMs: Math.max(0, Math.round(now() - startedAt)),
        };
        if (conversation?.state === "stopped") return result("unknown", 2, "wait_response_exited", "The agent's chat runtime stopped without an observed response completion; its response outcome is unknown.");
        // Between runtimes or after a failed read, look again; the last
        // observation stays and nothing is inferred from the gap.
        if (conversation?.state === "observed") {
          if (target.interactionSessionId !== undefined &&
              (target.interactionSessionId !== conversation.interactionSessionId ||
                target.timelineEpoch !== conversation.timelineEpoch)) return result("unknown", 2, "wait_generation_changed", "The agent's conversation was replaced. The old response is not completed by a replacement.");
          if (target.interactionSessionId === undefined) pinConversation(target, conversation);
          observation = conversation;
          if (turnAdvanced(conversation.turnCompletedSequence, target.afterTurnSequence)) return result("completed", 0);
          if (conversation.attention !== "none") return result("unknown", 2, "wait_response_attention_required", "The agent requests attention; inspect its input, approval or error before continuing.");
        }
      } else {
        const { runtime, liveness } = report.session;
        diagnostic = {
          reason: !liveness.exactGeneration ? "host_generation_unobserved"
            : !runtime.agentRuntimeState ? "response_observation_missing" : "awaiting_completed_turn",
          health: liveness.health,
          exactGeneration: liveness.exactGeneration,
          ...(chatUnknown ? { chatRuntimeUnknown: chatUnknown } : {}),
          observedAtDurationMs: Math.max(0, Math.round(now() - startedAt)),
        };
        // A single failed Host probe must not terminate a previously pinned wait.
        // Keep its last response and cursor, but never treat the manifest as live evidence.
        if (!liveness.exactGeneration && observation) {
          const untilOverdue = subject === "message" && options.unreadLimit && Number.isSafeInteger(observation?.timeline?.queuedAtMs)
        ? Math.max(1, (observation.timeline.queuedAtMs + options.unreadLimit.ms) - wallNow())
        : Infinity;
      await pause(Math.min(500, untilOverdue, Math.max(1, options.timeoutMs - (now() - startedAt))));
          continue;
        }
        if (!liveness.exactGeneration || !runtime.agentRuntimeState) return result("unknown", 2, "wait_response_unavailable", "Observation ended before the deadline because an exact Host response observation is unavailable. See diagnostic.reason and nextAction; process liveness or silence cannot prove completion.");
        if ((target.generation && !sameGeneration(target.generation, runtime.generation)) ||
            (target.terminalEpoch && target.terminalEpoch !== runtime.generation.terminalEpoch)) return result("unknown", 2, "wait_generation_changed", "The Session generation changed. The old response is not completed by a replacement.");
        target.generation ??= runtime.generation;
        target.terminalEpoch ??= runtime.generation.terminalEpoch;
        const current = runtime.agentRuntimeState;
        target.afterTurn ??= current.turnCompletedCount;
        if (BigInt(current.revision) >= latestRevision) {
          latestRevision = BigInt(current.revision);
          observation = current;
          if (BigInt(current.turnCompletedCount) > BigInt(target.afterTurn)) return result("completed", 0);
          if (current.lifecycle === "exited") return result("unknown", 2, "wait_response_exited", "The provider exited without an observed response completion; its response outcome is unknown.");
          if (current.attention !== "none") return result("unknown", 2, "wait_response_attention_required", "The provider requests attention; inspect its input, approval or error before continuing.");
        }
      }
      const untilOverdue = subject === "message" && options.unreadLimit && Number.isSafeInteger(observation?.timeline?.queuedAtMs)
        ? Math.max(1, (observation.timeline.queuedAtMs + options.unreadLimit.ms) - wallNow())
        : Infinity;
      await pause(Math.min(500, untilOverdue, Math.max(1, options.timeoutMs - (now() - startedAt))));
    }
    return result("unknown", 130, "wait_interrupted", "Only this observer was interrupted; its target was not stopped.");
  } catch (error) {
    return signal?.aborted
      ? result("unknown", 130, "wait_interrupted", "Only this observer was interrupted; its target was not stopped.")
      : result("unknown", 2, error.code ?? "wait_observation_failed", error.message);
  }
}

/** The wait for the next child to settle after a children result, for the
 * same parent and backend. */
function nextChildrenWait(options, cursor) {
  return dureCommandLine(["wait", "--children", "next", "--after", cursor,
    ...(options.query === undefined ? [] : [options.query]),
    ...(options.workspaceId === undefined ? [] : ["--workspace", options.workspaceId]),
    ...(options.backendSpecified ? ["--backend", options.backend] : [])]);
}

/** The tracking file at `path`; one that isn't there is said as that. */
function trackingFile(path) {
  try {
    return readMessageTracking(path);
  } catch (error) {
    if (!["ENOENT", "ENOTDIR"].includes(error?.code)) throw error;
    return invalid(`No tracking file at ${path}: --message takes the receiptPath that dure send --track printed.`);
  }
}

export async function runWaitCommand(args, { resolveContext, hmuxCommand, signal, output = (text) => process.stdout.write(text) }) {
  let options;
  let report;
  try {
    options = parseWaitArguments(args);
    if (options.help) { output(WAIT_HELP); return 0; }
    const tracking = options.subject === "message" ? trackingFile(options.messagePath) : undefined;
    if (tracking) {
      if (options.backendSpecified && options.backend !== tracking.backendId) invalid("Receipt backend mismatch");
      options.backend = tracking.backendId; options.backendSpecified = true;
    }
    report = await collectWait(options, { ...await resolveContext(options), tracking, hmuxCommand, signal });
  } catch (error) {
    // The CLI's refusal from resolveContext ends the command.
    if (error instanceof CommandExit) throw error;
    report = { apiVersion: "dure.wait/v1", state: "unknown", error: { code: "wait_arguments_invalid", message: error.message }, exitCode: 2 };
  }
  // The selected condition is still unmet. Keep the wait exit code and
  // JSON contract, but tell the person why the inbox is waiting.
  if (!options?.json && report.error?.code === "wait_timeout" && !report.error.cause &&
      intentionalWake(report.diagnostic?.wakeReasonCode)) {
    output(`${report.diagnostic.message}\n`);
    return report.exitCode;
  }
  const children = report.subject === "children" && Array.isArray(report.observation?.children) ? report.observation.children : [];
  const shown = shortIds(children.map((child) => child.agentId));
  const childLines = children.flatMap((child) => [
    `  ${child.name}\t${shown(child.agentId)}\t${child.state}\n`,
    ...firstPromptLines(child.firstPrompt, { name: child.name, selector: child.agentId, backendId: report.backendId },
      child.state === "launch_failed" ? undefined : child.state).map(line => `  ${line}\n`),
  ]).join("");
  const history = report.firstPrompt?.state === "written" || (["let_go", "unknown"].includes(report.firstPrompt?.state) &&
    !["wait_task_start_failed", "wait_first_prompt_lost", "wait_first_prompt_unknown"].includes(report.error?.code))
    ? firstPromptLines(report.firstPrompt, {}, report.error?.code === "wait_task_incomplete" ? "turn_completed" : report.state)[0] + "\n" : "";
  const nextLine = report.subject === "children" && report.observation?.cursor
    ? `next: ${nextChildrenWait(options, report.observation.cursor)}\n` : "";
  const timelineLine = report.subject === "message" && report.observation?.timeline
    ? `Timeline: ${formatDeliveryTimeline(report.observation.timeline)}\n` : "";
  output(options?.json || args.includes("--json") ? `${JSON.stringify(report)}\n`
    : `${report.subject ?? "wait"}: ${report.state}${report.error ? ` — ${report.error.code}: ${report.error.message}` : " (selected condition only; other completion states are not implied)"}\n${timelineLine}${history}${childLines}${nextLine}${report.diagnostic?.message ? `${report.diagnostic.message}\n` : ""}`);
  return report.exitCode;
}

function unreadOverdueMessage(recipient, timeline, unreadLimit, nowMs) {
  const target = recipient ? `to ${recipient} ` : "";
  const age = timeline.unreadMs !== undefined ? ageText(0, timeline.unreadMs) : unreadLimit.label;
  const wake = timeline.wake?.state
    ? ` (wake: ${timeline.wake.state}${timeline.wake.reasonCode ? `, ${timeline.wake.reasonCode}` : ""})`
    : "";
  const line = formatDeliveryTimeline(timeline, { nowMs });
  return `Message ${target}has stayed unread for ${age}, past the ${unreadLimit.label} limit${wake}. ${line}. Do not resend without checking the target.`;
}
