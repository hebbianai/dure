/**
 * What the attached agent is doing, as the relay tells this phone.
 *
 * The gateway seeds every relayed structured attach with the agent's runtime
 * state and forwards each change as a JSON control record beside the binary
 * viewport frames. The literals mirror `HmuxAgentRuntimeState` in
 * `src/lib/ipc/hmuxContracts.ts`; the mobile record arrives raw (snake_case,
 * `u64` counters as decimal strings), so it is parsed here once into a typed
 * value and never re-validated downstream.
 */

import { type AgentApprovalRequest, parseAgentApprovalRequest } from "@/lib/agents/approvalRequest";
import { type AgentInputReason, parseInputReason } from "@/lib/agents/inputReason";
import { type AgentQuestionRequest, parseAgentQuestionRequest } from "@/lib/agents/questionRequest";
import { type AgentStartupGate, parseStartupGate } from "@/lib/agents/startupGate";
import { type TerminalTurnFailure, parseTerminalTurnFailure } from "@/lib/agents/terminalTurnFailure";

type AgentAttention = "none" | "input_required" | "approval_required" | "error";

/** What the running program reports about itself (OSC 7501), as the Host relays it. */
type ProgramStatusState = "idle" | "working" | "blocked" | "done" | "error";

export interface AgentRuntimeState {
  readonly lifecycle: "starting" | "running" | "exited";
  readonly compactingSinceMs?: number;
  readonly quietSinceMs?: number;
  readonly activity: "working" | "waiting";
  readonly attention: AgentAttention;
  /** The identity of the moment that wants attention — an approval's id, while one is pending. */
  readonly attentionId?: string;
  /** Host revision, `u64` as a decimal string. */
  readonly revision: string;
  /**
   * Host turn counter, `u64` as a decimal string. The Host omits it on the
   * wire while it is zero and defines absence as zero, so it is always known
   * here: `"0"` until the first turn ends.
   */
  readonly turnCompletedCount: string;
  /**
   * What the pending approval asks, when its provider said so. Only beside
   * `approval_required`; a new request comes with a new `attentionId`.
   * Missing from older computers, and for prompts that are not a plain approval.
   */
  readonly approvalRequest?: AgentApprovalRequest;
  /**
   * What the pending question asks, while the terminal shows its dialog. Only
   * beside `input_required`; a new question comes with a new `attentionId`.
   * Missing from older computers, and for any other wait.
   */
  readonly questionRequest?: AgentQuestionRequest;
  /**
   * `login` when the agent's account is signed out (its sign-in is missing or
   * expired) and it runs nothing until someone signs in. Only beside
   * `input_required`; missing from older computers.
   */
  readonly startupGate?: AgentStartupGate;
  /**
   * Why the Host itself waits on the person, beside `input_required`: a
   * dialog in the terminal, Claude's one-time Code Mode question there, or
   * messages unsent text at the prompt holds
   * (beside `heldPrompts`). Missing from older computers, and for a reason
   * this build does not know: a plain input wait.
   */
  readonly inputReason?: AgentInputReason;
  /**
   * How many agent prompts, such as inbox messages, unsent text at the
   * agent's prompt holds back. Only while it holds any; missing from older
   * computers.
   */
  readonly heldPrompts?: { readonly count: number };
  /**
   * What the running program last reported about itself. The Host admits a
   * prompt during a turn only while it says `working`. Missing from older
   * computers, from programs that report nothing, and when the state is one
   * this build does not know.
   */
  readonly programStatus?: ProgramStatusState;
  /**
   * The agent's turn ended, but background work it started (child agents,
   * shells, monitors, scheduled wakeups) keeps it working. Only beside
   * `working`; missing from older computers.
   */
  readonly backgroundWork?: true;
  /**
   * Why the provider's last turn failed, beside `attention: "error"` (#4724).
   * Missing from older computers and for a reason this build does not know.
   */
  readonly turnFailure?: TerminalTurnFailure;
}

/**
 * The identity of the wait a state raised. The Host names every one; if one
 * ever arrives unnamed, its revision keeps it distinct from the last one
 * rather than letting it ride on that one's proof or notice.
 */
function waitIdentity(state: AgentRuntimeState): string {
  return state.attentionId ?? `revision:${state.revision}`;
}

/**
 * The identity of the approval a state waits on, or none. The one rule for
 * both the Face ID gate and the notifier.
 */
export function approvalIdentity(state: AgentRuntimeState): string | undefined {
  return state.attention === "approval_required" ? waitIdentity(state) : undefined;
}

/** The identity of the sign-in a state waits on, or none. */
export function signInIdentity(state: AgentRuntimeState): string | undefined {
  return state.startupGate === undefined ? undefined : waitIdentity(state);
}

const LIFECYCLES: ReadonlySet<AgentRuntimeState["lifecycle"]> = new Set([
  "starting",
  "running",
  "exited",
]);
const ACTIVITIES: ReadonlySet<AgentRuntimeState["activity"]> = new Set(["working", "waiting"]);
const ATTENTIONS: ReadonlySet<AgentAttention> = new Set([
  "none",
  "input_required",
  "approval_required",
  "error",
]);
const PROGRAM_STATES: ReadonlySet<ProgramStatusState> = new Set([
  "idle",
  "working",
  "blocked",
  "done",
  "error",
]);

/**
 * Recognises exactly `{kind:"control",body:{kind:"agent_runtime_state",payload}}`.
 *
 * Null for anything else — viewport bytes, exit and error notices, a closed
 * record, malformed JSON — so the caller can try it first and fall through.
 * Never throws.
 */
export function parseAgentRuntimeRecord(bytes: Uint8Array): AgentRuntimeState | null {
  let value: unknown;
  try {
    value = JSON.parse(new TextDecoder().decode(bytes));
  } catch {
    return null;
  }
  const payload = runtimePayload(value);
  if (!payload) return null;

  const { lifecycle, activity, attention, revision } = payload;
  const quietSinceMs = payload.quiet_since_unix_ms;
  if (
    !isOneOf(LIFECYCLES, lifecycle) ||
    !isOneOf(ACTIVITIES, activity) ||
    !isOneOf(ATTENTIONS, attention) ||
    typeof revision !== "string"
  ) {
    return null;
  }
  const attentionId = optionalString(payload, "attention_id");
  const turnCompletedCount = optionalString(payload, "turn_completed_count");
  if (attentionId === null || turnCompletedCount === null) return null;
  const approvalRequest =
    attention === "approval_required" ? parseApprovalRequest(payload.approval_request) : undefined;
  const questionRequest =
    attention === "input_required" ? parseQuestionRequest(payload.question_request) : undefined;
  const startupGate = parseStartupGate({ lifecycle, attention, startupGate: payload.startup_gate });
  const programStatus = parseProgramStatus(payload.program_status);
  const backgroundWork = payload.background_work === true && activity === "working";
  const heldPrompts = lifecycle === "running" ? parseHeldPrompts(payload.held_prompts) : undefined;
  const inputReason = parseInputReason({ attention, inputReason: payload.input_reason }, heldPrompts);
  const turnFailure = parseTerminalTurnFailure({ lifecycle, attention, turnFailure: payload.turn_failure });

  return {
    lifecycle,
    activity,
    attention,
    ...(lifecycle === "running" && Number.isSafeInteger(payload.compacting_since_unix_ms)
      ? { compactingSinceMs: payload.compacting_since_unix_ms as number } : {}),
    ...(lifecycle === "running" && typeof quietSinceMs === "number" && Number.isSafeInteger(quietSinceMs) && quietSinceMs > 0
      ? { quietSinceMs } : {}),
    ...(attentionId === undefined ? {} : { attentionId }),
    revision,
    turnCompletedCount: turnCompletedCount ?? "0",
    ...(approvalRequest ? { approvalRequest } : {}),
    ...(questionRequest ? { questionRequest } : {}),
    ...(startupGate ? { startupGate } : {}),
    ...(inputReason ? { inputReason } : {}),
    ...(heldPrompts ? { heldPrompts } : {}),
    ...(programStatus ? { programStatus } : {}),
    ...(backgroundWork ? { backgroundWork } : {}),
    ...(turnFailure ? { turnFailure } : {}),
  };
}

/**
 * The held count, `u64` as the Host's decimal string, or none. Like the
 * approval's content it can never make the state itself unreadable.
 */
function parseHeldPrompts(value: unknown): { count: number } | undefined {
  if (!isRecord(value) || typeof value.count !== "string" || !/^[1-9]\d*$/.test(value.count)) {
    return undefined;
  }
  const count = Number(value.count);
  return Number.isSafeInteger(count) ? { count } : undefined;
}

/**
 * The program's reported state, or none. Like the approval's content it can
 * never make the state itself unreadable: anything else reads as no report.
 */
function parseProgramStatus(value: unknown): ProgramStatusState | undefined {
  return isRecord(value) && isOneOf(PROGRAM_STATES, value.state) ? value.state : undefined;
}

/**
 * The approval's content, or none. The relayed record spells it snake_case;
 * the shared reader leaves anything malformed out, so a newer computer can
 * never make the state itself unreadable. What "Always allow" saves is the
 * Host's `always.rule` (#2078), and why the agent asks its `reason` (#2704).
 */
function parseApprovalRequest(value: unknown): AgentApprovalRequest | undefined {
  if (!isRecord(value)) return undefined;
  return parseAgentApprovalRequest({
    toolName: value.tool_name,
    summary: value.summary,
    choices: value.choices,
    dialogName: value.dialog_name,
    whole: value.whole,
    alwaysRule: isRecord(value.always) ? value.always.rule : undefined,
    reason: value.reason,
  });
}

/** The question's content, or none, by the rule of [`parseApprovalRequest`]. */
function parseQuestionRequest(value: unknown): AgentQuestionRequest | undefined {
  if (!isRecord(value) || !Array.isArray(value.questions)) return undefined;
  return parseAgentQuestionRequest({
    questions: value.questions.map((question: unknown) =>
      isRecord(question)
        ? { ...question, multiSelect: question.multi_select, otherAnswer: question.other_answer }
        : question,
    ),
    dialogName: value.dialog_name,
  });
}

function runtimePayload(value: unknown): Record<string, unknown> | null {
  if (!isRecord(value) || value.kind !== "control") return null;
  const body = value.body;
  if (!isRecord(body) || body.kind !== "agent_runtime_state") return null;
  return isRecord(body.payload) ? body.payload : null;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function isOneOf<T extends string>(set: ReadonlySet<T>, value: unknown): value is T {
  return typeof value === "string" && (set as ReadonlySet<string>).has(value);
}

/** `undefined` when absent, `null` when present but not a string. */
function optionalString(record: Record<string, unknown>, key: string): string | undefined | null {
  if (!(key in record) || record[key] === null || record[key] === undefined) return undefined;
  return typeof record[key] === "string" ? record[key] : null;
}
