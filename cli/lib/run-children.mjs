import { askingFirstPrompt, firstPromptAnswer } from "./run-first-prompt.mjs";
import { randomUUID } from "node:crypto";
import { backendObservesRunConversations, readRunConversation } from "./agent-spawn-query.mjs";
import { spawnParentFields, validSpawnParentAgent } from "./contracts/spawn-parent.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { validRunPage } from "./run-agent-selection.mjs";
import { boundedString, decimal } from "./session-runtime-projection.mjs";
import { collectSessionQuery } from "./session-query.mjs";

/**
 * The Runs a parent started and where each child stands. A backend with
 * agent_spawn.children.v1 reports both: the Runs that record the parent,
 * and each launched child's settlement by the rule its result Messages use.
 * An older backend leaves the CLI to list every Run and read each child
 * itself (`listChildRuns`, `classifyChild`).
 */
export const AGENT_SPAWN_CHILDREN_CAPABILITY = "agent_spawn.children.v1";
const CHILDREN_OPERATION = "agent_spawn.children";
const MAX_CHILD_LISTING_PAGES = 64;

/** Why a child reads as working without being read: its observation failed,
 * or the Host has not confirmed its Session generation. A wait keeps what it
 * last read of that child. */
export const UNREAD_CHILD_REASONS = new Set(["observation_unavailable", "host_generation_unobserved"]);

/** The state of each settlement the backend reports for a launched child.
 * A child stopped through Dure has ended like one whose provider exited; a
 * failed reading is not a state of the child, so it keeps working. */
const SETTLEMENT_STATES = Object.freeze({
  launch_failed: { state: "launch_failed" },
  turn_completed: { state: "turn_completed" },
  input_required: { state: "attention_required", attention: "input_required" },
  dialog_open: { state: "attention_required", attention: "dialog_open" },
  held_prompts: { state: "attention_required", attention: "held_prompts" },
  approval_required: { state: "attention_required", attention: "approval_required" },
  error: { state: "attention_required", attention: "error" },
  exited: { state: "exited" },
  stopped: { state: "exited" },
  working: { state: "working" },
  unobservable: { state: "unobservable", reason: "response_observation_missing" },
  unavailable: { state: "working", reason: "observation_unavailable" },
});
const SETTLEMENT_KEYS = new Set(["state", "turnCompletedCount", "turnCompletedSequence", "errorCode"]);

const LAUNCH_FAILED = new Set(["failed", "manual_intervention_required"]);
const LAUNCH_INCOMPLETE = new Set(["retry_required", "inspect_before_retry", "prompt_delivery_uncertain"]);

/** How far a Run's launch is from succeeding, by its record's (or receipt's)
 * `launchState`: `launching` while it goes on by itself, `launch_failed`, or
 * `launch_incomplete` when it stopped short and waits for someone to inspect
 * or retry it; null once it launched. */
export function unfinishedLaunch(run) {
  if (LAUNCH_FAILED.has(run.launchState)) return { state: "launch_failed" };
  if (LAUNCH_INCOMPLETE.has(run.launchState)) return { state: "launch_incomplete" };
  return run.launchState === "succeeded" ? null : { state: "launching" };
}

function backendReportsChildren(backend) {
  return backend?.profile?.expected?.capabilities?.includes(AGENT_SPAWN_CHILDREN_CAPABILITY) === true;
}

function sameParent(left, right) {
  return left?.sessionId === right?.sessionId && left?.workspaceId === right?.workspaceId;
}

/** Whether a listed Run records this parent: the same Agent, or the same
 * exact Session. */
function isChildOf(run, parent) {
  return validSpawnParentAgent(parent)
    ? run.parentAgent?.agentId === parent.agentId
    : sameParent(run.parent, parent);
}

/** Older backends attach a settlement only after launch or a confirmed write.
 * A newer one also reports the child while the original prompt is unresolved or lost. */
function validSettlement(run) {
  const { settlement, launchState } = run;
  const prompt = firstPromptAnswer(run.firstPrompt);
  if (settlement === undefined) return launchState !== "succeeded" && prompt?.state !== "written" && run.outcomeId === undefined;
  if (launchState !== "succeeded" && !prompt) return false;
  if (run.outcomeId !== undefined && !/^[0-9a-f]{32}$/u.test(run.outcomeId)) return false;
  const turn = (value) => value === undefined || value === null || decimal(value);
  return Object.hasOwn(SETTLEMENT_STATES, settlement?.state) &&
    Object.keys(settlement).every((key) => SETTLEMENT_KEYS.has(key)) &&
    turn(settlement.turnCompletedCount) && turn(settlement.turnCompletedSequence) &&
    (settlement.state === "unavailable"
      ? boundedString(settlement.errorCode)
      : settlement.errorCode === undefined);
}

/** A child from the backend's listing: its launch, otherwise where the
 * backend says it stands and the outcome that is. */
function settledChild(run) {
  const { state, ...detail } = run.settlement ?? {};
  const firstPrompt = firstPromptAnswer(run.firstPrompt);
  const current = SETTLEMENT_STATES[state];
  const settled = { ...current, ...detail, ...(firstPrompt ? { firstPrompt } : {}), ...(run.outcomeId ? { outcomeId: run.outcomeId } : {}) };
  if (state === "unavailable" || current?.state === "attention_required" || state === "turn_completed" ||
      (state === "working" && firstPrompt?.state === "let_go") ||
      (current?.state === "exited" && (firstPrompt?.state === "unknown" ||
        (firstPrompt?.reason !== "agent_exited" && detail.turnCompletedCount == null))) ||
      BigInt(detail.turnCompletedCount ?? detail.turnCompletedSequence ?? 0) > 0n) return settled;
  if (firstPrompt?.state === "held") return { state: "launching", firstPrompt };
  if (firstPrompt?.state === "let_go") return { state: "launch_failed", firstPrompt };
  if (firstPrompt?.state === "unknown") return { state: "unobservable", firstPrompt };
  return (!firstPrompt && unfinishedLaunch(run)) || settled;
}

function invalidResponse() {
  return Object.assign(new Error("The backend returned an invalid listing of children."), {
    code: "runs_response_invalid",
  });
}

function listingIncomplete() {
  return {
    error: {
      code: "wait_children_listing_incomplete",
      message: `Stopped after ${MAX_CHILD_LISTING_PAGES} pages of Run records.`,
    },
  };
}

/** Every Run that records this parent, each launched one with its
 * settlement, from a backend that reports them. */
export async function readChildren({
  backend,
  parent,
  deadlineMs,
  requestBackend = performBackendProfileRequest,
}) {
  const children = [];
  let after = null;
  for (let page = 0; page < MAX_CHILD_LISTING_PAGES; page += 1) {
    const response = await askingFirstPrompt(requestBackend).requestBackend(backend.profile, {
      requestId: randomUUID(),
      operation: CHILDREN_OPERATION,
      requiredCapabilities: [AGENT_SPAWN_CHILDREN_CAPABILITY],
      body: { schemaVersion: 1, ...spawnParentFields(parent), ...(after ? { after } : {}) },
    }, { ...backend.transportOptions, ...(deadlineMs === undefined ? {} : { deadlineMs }) });
    const listed = response.result;
    if (!validRunPage(listed) ||
        listed.runs.some((run) => (after && run.operationId <= after) || !isChildOf(run, parent) ||
          !validSettlement(run))) {
      throw invalidResponse();
    }
    children.push(...listed.runs);
    after = listed.nextCursor;
    if (after === null) return { children };
  }
  return listingIncomplete();
}

/** Every Run record whose recorded parent is exactly this Session or Agent,
 * read from a backend without agent_spawn.children.v1. The Run list is paged
 * by operation ID; a parent reads all of it once. */
export async function listChildRuns({ parent, backend, listRuns, deadlineMs }) {
  const children = [];
  let cursor;
  for (let page = 0; page < MAX_CHILD_LISTING_PAGES; page += 1) {
    const listed = await listRuns({ backend, cursor, deadlineMs });
    if (listed.error) return { error: listed.error };
    children.push(...listed.page.runs.filter((run) => isChildOf(run, parent)));
    cursor = listed.page.nextCursor;
    if (cursor === null) return { children };
  }
  return listingIncomplete();
}

/**
 * Classify one child on a backend without agent_spawn.children.v1, from its
 * Run record and its observation: the backend's reading of the chat
 * conversation it runs on now, otherwise the Host's observation of its
 * Session. A child is settled when it has finished at least one turn and is
 * idle, its provider exited, it waits for input or approval, or its launch
 * failed or stopped short. Silence and terminal output are never evidence.
 */
export function classifyChild(run, sessionReport, conversation) {
  const launch = unfinishedLaunch(run);
  if (launch) return launch;
  if (conversation) return classifyConversation(conversation);
  if (typeof run.sessionId !== "string") {
    return { state: "unobservable", reason: "chat_runtime" };
  }
  if (!sessionReport || sessionReport.error) {
    return { state: "working", reason: "observation_unavailable" };
  }
  const { liveness, runtime } = sessionReport.session;
  if (liveness.state === "exited") return { state: "exited" };
  const current = runtime.agentRuntimeState;
  if (!liveness.exactGeneration) return { state: "working", reason: "host_generation_unobserved" };
  if (!current) return { state: "unobservable", reason: "response_observation_missing" };
  const turnCompletedCount = current.turnCompletedCount;
  if (current.lifecycle === "exited") return { state: "exited", turnCompletedCount };
  if (current.attention !== "none") {
    return { state: "attention_required", attention: current.attention, turnCompletedCount };
  }
  if (current.activity === "waiting" && current.backgroundWork !== true &&
      BigInt(turnCompletedCount) > 0n) {
    return { state: "turn_completed", turnCompletedCount };
  }
  return { state: "working", turnCompletedCount };
}

/** A chat child, from the backend's reading of its conversation. A finished
 * turn is named by its position in the conversation, which only grows. */
function classifyConversation(conversation) {
  if (conversation.state === "unavailable") {
    return { state: "working", reason: "observation_unavailable" };
  }
  if (conversation.state === "stopped") return { state: "exited" };
  const { attention, turnCompletedSequence } = conversation;
  if (attention !== "none") return { state: "attention_required", attention, turnCompletedSequence };
  if (conversation.quiescent && turnCompletedSequence !== null) {
    return { state: "turn_completed", turnCompletedSequence };
  }
  return { state: "working", turnCompletedSequence };
}

function childEntry(run, state) {
  return {
    agentId: run.agentId, name: run.name, operationId: run.operationId,
    sessionId: run.sessionId ?? null, workspaceId: run.workspaceId, launchState: run.launchState,
    ...state,
  };
}

function failure(error) {
  return { error: { code: error.code ?? "wait_observation_failed", message: error.message } };
}

/**
 * Observes every child of `parent` once per call, as `{ children }` with
 * one state per Run, or `{ error }` when its Run records can't be read. The
 * backend reports both when it can; otherwise the Run records are listed
 * and each child is read on the runtime it runs on now.
 */
export function childrenObserver({
  parent, backend, sessionBackend = backend, hmuxCommand,
  read = readChildren, listRuns, observeRun = readRunConversation, querySession = collectSessionQuery,
}) {
  if (backendReportsChildren(backend)) {
    return async (deadlineMs) => {
      try {
        const listed = await read({ backend, parent, deadlineMs });
        return listed.error ? listed : { children: listed.children.map((run) => childEntry(run, settledChild(run))) };
      } catch (error) {
        return failure(error);
      }
    };
  }
  const observesConversations = backendObservesRunConversations(backend);
  let runs = null;
  return async (deadlineMs) => {
    // Launch states change only until each child's launch settles; the Run
    // records are re-read while any child is still launching.
    if (!runs || runs.some((run) => unfinishedLaunch(run)?.state === "launching")) {
      const listed = await listChildRuns({ parent, backend, listRuns, deadlineMs });
      if (listed.error) return listed;
      runs = listed.children;
    }
    const children = await Promise.all(runs.map(async (run) => {
      const launched = run.launchState === "succeeded";
      // The backend names the chat conversation a child runs on now; any
      // other child is read through its terminal Session.
      const conversation = launched && observesConversations
        ? await observeRun({ backend, operationId: run.operationId, deadlineMs })
          .catch((error) => ({ state: "unavailable", errorCode: error.code ?? "wait_observation_failed" }))
        : undefined;
      const observed = conversation || !launched || typeof run.sessionId !== "string"
        ? undefined
        : await querySession({ action: "show", sessionId: run.sessionId, workspaceId: run.workspaceId,
          hmuxCommand, backend: sessionBackend, deadlineMs })
          .catch((error) => ({ error: { code: error.code ?? "wait_observation_failed" } }));
      return childEntry(run, classifyChild(run, observed, conversation));
    }));
    return { children };
  };
}
