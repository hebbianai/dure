// 에이전트 표시 상태 모델의 순수 로직 — 결정표와 검증만.
// zustand/Tauri 없이 vitest로 검증 가능해야 한다.
//
// 중재 원칙(hmux 아키텍처 불변식):
// - Hmux 세션의 lifecycle/activity는 exact attachment로 들어온 Host 권위다.
// - agentActivity is presentation-only lifecycle evidence while an exact Host
//   projection is unavailable; it never invents semantic attention or done.

import type {
  RecoveryFaultOver,
  RecoveryLimitReached,
  SignedOutSwitch,
} from "@/lib/agents/accountRecoveryContract";
import {
  stoppedAtLimit,
  type TurnFailureReason,
} from "@/lib/agents/chat/turnFailureReason";
import type { AgentInputReason } from "@/lib/agents/inputReason";
import type { AgentStartupGate } from "@/lib/agents/startupGate";
import { matchedLimitReached } from "@/lib/agents/terminalTurnFailure";
import type { AgentActivity } from "@/types";

/** 표시 상태 — 기존 AgentActivity(4종)에 input/blocked/error를 더한 상위
 * 집합. input은 정상 입력 대기, blocked는 승인 필요, error는 원인 조사다.
 * signedOut is an input wait the agent cannot leave by itself: its account's
 * sign-in is missing or expired, so someone signs in or recovery moves it.
 * 화면에서는 구분하되 알림/에피소드 계층은 attentionEquivalentState로 같은
 * attention 계열로 취급해 기존 dedupe 계약을 보존한다. */
export type AgentDisplayState =
  | "unknown"
  | "connecting"
  | "working"
  | "error"
  | "limit"
  | "input"
  | "signedOut"
  | "blocked"
  | "waiting"
  | "exited";

/** Whether `state` is a failed turn: an error, or a usage/rate limit that
 * stopped it. Both need a person and show the failure bar and stop words;
 * only `error` draws a red mark, while `limit` takes the person-wait accent. */
export function isFailedDisplayState(
  state: AgentDisplayState | undefined,
): state is "error" | "limit" {
  return state === "error" || state === "limit";
}

/** 알림·unread 에피소드 계층의 등가 상태 — input/error/limit는 기존 blocked
 * 에피소드 정책을 그대로 쓴다. 표시만 분리해 정상 입력 대기와 실제 승인·오류를
 * 같은 빨간 점으로 오해하지 않게 한다. A sign-out is its own episode: whatever
 * wait came before it, being signed out is news to the person. */
export function attentionEquivalentState(
  state: AgentDisplayState,
): Exclude<AgentDisplayState, "error" | "limit" | "input"> {
  return isFailedDisplayState(state) || state === "input" ? "blocked" : state;
}

/** The episode families that wait for a person; entering one is an episode. */
export const PERSON_WAIT_EPISODES: ReadonlySet<AgentDisplayState> = new Set([
  "blocked",
  "signedOut",
]);

/** Whether the provider's turn runs: the one rule for whether an agent reads
 * as working wherever a person sees it, as `dure ls` reads it
 * (`cli/lib/session-activity.mjs`). Work a turn left keeps the Host's
 * `activity` working, which checks that protect that work read instead. */
export function hostTurnRuns(
  runtime: Pick<HmuxStateInput, "activity" | "backgroundWork">,
): boolean {
  return runtime.activity === "working" && runtime.backgroundWork !== true;
}

/** What a Host projection's activity and attention stand for, apart from its
 * lifecycle. The state model and every session surface read it, so they never
 * disagree on what a wait is. A wait for a person outranks activity; the Host
 * raises one only beside `waiting`; otherwise it works while `hostTurnRuns`. */
export function hostActivityDisplayState(
  runtime: Pick<
    HmuxStateInput,
    "activity" | "attention" | "startupGate" | "backgroundWork" | "turnFailure"
  >,
): Extract<
  AgentDisplayState,
  "working" | "waiting" | "error" | "limit" | "input" | "signedOut" | "blocked"
> {
  switch (runtime.attention) {
    case "error":
      return stoppedAtLimit(runtime.turnFailure) ? "limit" : "error";
    case "input_required":
      return runtime.startupGate === "login" ? "signedOut" : "input";
    case "approval_required":
      return "blocked";
    case "none":
      return hostTurnRuns(runtime) ? "working" : "waiting";
  }
}

export interface HmuxStateInput {
  /** 같은 세션 재생·재접속을 가르는 Host terminal generation. */
  terminalEpoch?: string;
  lifecycle: "starting" | "running" | "exited";
  activity: "working" | "waiting";
  attention: "none" | "input_required" | "approval_required" | "error";
  /** host가 부여한 attention 식별자 — blocked 에피소드 dedupe 서명에만 쓴다 */
  attentionId?: string;
  /** When that attention began, on the Host's clock (Unix ms). Older Hosts
   * and backends omit it. */
  attentionSinceUnixMs?: number;
  /** Why the provider's last turn failed, beside `error`. */
  turnFailure?: TurnFailureReason;
  compactingSinceUnixMs?: number;
  /** Host-owned observation authority. */
  source?:
    | "provider_event"
    | "orchestration_event"
    | "controller_input"
    | "process_lifecycle";
  /** host 완료 카운터(u64 → 10진 문자열) — 증가가 곧 턴 완료 에피소드다.
   *  triple(활동/attention/lifecycle)이 그대로여도 완료를 잃지 않는다. */
  turnCompletedCount?: string;
  /** Beside `working`: the turn ended, and only work it left (a shell, a
   *  subagent, a scheduled prompt) runs or waits. Older Hosts omit it. */
  backgroundWork?: boolean;
  /** The gate the provider is stopped at, beside `input_required`. */
  startupGate?: AgentStartupGate;
  /** Why the Host itself waits on the person, which no provider report
   * covers: a dialog the program shows in its terminal, or prompts the
   * person's unsent text holds. */
  inputReason?: AgentInputReason;
}

/** Legacy presentation fallback before a runtime observation lifetime exists.
 * Managed streams explicitly withdraw unavailable observations as unknown. */
export const UNOBSERVED_AGENT_ACTIVITY: AgentActivity = "exited";

export interface AgentTierInputs {
  /** Presentation lifecycle while the Host projection is unavailable; absent
   * when nothing in this window recorded one. */
  heuristic?: AgentActivity;
  /** Existing exact managed Host census projection. It fences impossible
   * legacy lifecycle values; semantic Host state still owns activity. */
  hmuxLiveness?: "alive" | "exited" | "unknown";
  /** Whether a current stream substantiates the retained Host snapshot. */
  hmuxObserved?: boolean;
  hmux?: HmuxStateInput;
  /** Where the agent's backend recovery moves an expired sign-in to another
   * account, as that backend last reported it. */
  signedOutSwitch?: Pick<
    SignedOutSwitch,
    "terminalEpoch" | "movingAttentionId" | "stoppedAttentionId"
  >;
  /** The error episode its backend's recovery was last done with; null when it
   * named none, and absent for an agent whose passing faults its
   * backend does not repair (#4529). */
  faultOver?: Omit<RecoveryFaultOver, "agentId"> | null;
  /** How long this window has watched the Host's current sign-out or failed
   * turn, or since when it knows the agent was told to go on after it; absent
   * when it has only just seen it. */
  episodeAgeMs?: number;
  /** When the agent's backend recovery continues it by itself after its usage
   * limit resets, while it waits for that. */
  continuesAtMs?: number;
  /** The terminal usage-limit episode its backend reported for this agent
   * while nothing continues it by itself (#4592), used when the Host itself
   * omitted `turnFailure`. */
  limitReached?: Pick<RecoveryLimitReached, "terminalEpoch" | "attentionId">;
}

/** While automatic account recovery waits for a usage limit's reset, an
 * error or limit reads as waiting rather than as needing the person. */
export function recoveryAdjustedDisplayState(
  state: AgentDisplayState,
  continuesAtMs: number | undefined,
): AgentDisplayState {
  return isFailedDisplayState(state) && continuesAtMs !== undefined
    ? "waiting"
    : state;
}

/** The mark of an agent that its backend put to rest (#3928): that of any idle
 * agent, since a message wakes it. An ended or unknown session's own mark
 * would say that something is wrong; its row's words say that it rests. */
export function restingMarkState(
  state: AgentDisplayState,
  restingSinceMs: number | undefined,
): AgentDisplayState {
  return restingSinceMs !== undefined && (state === "exited" || state === "unknown") ? "waiting" : state;
}

/** A resting agent whose last turn failed: `"limit"` when its account's usage
 * or rate limit stopped it, `true` for any other or unnamed failure. Both are
 * truthy so callers that only check whether it rests after a failure keep
 * working without a second map. */
export type RestingAfterFailure = true | "limit";

/** The state that a mark, a list or a count shows for an ended session whose
 * agent rests after a failed turn (#3928): that failure, or `"limit"` when a
 * usage/rate limit stopped it, as before the rest. What reads whether a
 * session runs, or tells of a change, reads the session's own state. */
export function shownAgentState(
  state: AgentDisplayState,
  restsAfterFailure: boolean | "limit" | undefined,
): AgentDisplayState {
  if (!restsAfterFailure || (state !== "exited" && state !== "unknown")) {
    return state;
  }
  return restsAfterFailure === "limit" ? "limit" : "error";
}

/** How long a sign-out recovery lists, but has not taken, still reads as
 * moving: the native scanner's interval twice, for it to see the sign-out
 * and the recovery owner to take it, and the recovery read's refresh once,
 * for the attempt to reach this window. Past it the owner has not taken the
 * episode, so nothing is moving the agent and the sign-out waits for a
 * person. */
export const SIGN_OUT_RECOVERY_GRACE_MS = 45_000;

/** How the backend's account recovery stands on this agent's expired
 * sign-in, while it moves it to another account: its running Host reports a
 * sign-out in the terminal recovery watches, and it is not the episode
 * recovery's last attempt there stopped on. `moving` once recovery's attempt
 * took the episode; `promised` while recovery lists the agent but has not
 * taken it yet, for one grace. The agent then reads connecting and its rows
 * say it is switching account; nobody is called for it. `undefined` when
 * nothing moves it. */
export function signOutRecovery({
  hmux,
  signedOutSwitch: move,
  episodeAgeMs = 0,
}: AgentTierInputs): "moving" | "promised" | undefined {
  if (
    hmux?.lifecycle !== "running" ||
    hostActivityDisplayState(hmux) !== "signedOut" ||
    move === undefined ||
    hmux.terminalEpoch !== move.terminalEpoch ||
    hmux.attentionId === undefined ||
    hmux.attentionId === move.stoppedAttentionId
  ) {
    return undefined;
  }
  if (hmux.attentionId === move.movingAttentionId) return "moving";
  return episodeAgeMs < SIGN_OUT_RECOVERY_GRACE_MS ? "promised" : undefined;
}

/** How long an agent that was told to go on is held for its turn to start: the
 * minute its backend gives it and the time until its list is read again. The
 * window counts it too, since the backend may go away meanwhile. */
const TURN_START_GRACE_MS = 75_000;

/** What its backend said of the error the agent shows. */
export function faultOutcome({ hmux, faultOver }: AgentTierInputs): RecoveryFaultOver["outcome"] | undefined {
  return faultOver && faultOver.terminalEpoch === hmux?.terminalEpoch && faultOver.attentionId === hmux?.attentionId
    ? faultOver.outcome
    : undefined;
}

/** Whether the person left the agent stopped at the error it shows, so that
 * error calls nobody. */
export function faultLeft(input: AgentTierInputs): boolean {
  return input.hmux?.attention === "error" && faultOutcome(input) === "left";
}

/** Whether a failed turn waits for what the backend says of it: a fault that
 * passes goes on by itself (#4529), and only the provider's own records tell
 * it from an error that lasts. Until the backend said which, for the time a
 * sign-out gets too, the agent reads as waiting and nobody is called; so it
 * does from when it was told to go on until its turn starts. */
export function faultHeld(input: AgentTierInputs): boolean {
  const { hmux, faultOver, episodeAgeMs = 0 } = input;
  if (
    hmux?.lifecycle !== "running" ||
    hmux.attention !== "error" ||
    hmux.turnFailure !== "provider_error" ||
    faultOver === undefined
  ) {
    return false;
  }
  const outcome = faultOutcome(input);
  if (outcome === "went_on") return episodeAgeMs < TURN_START_GRACE_MS;
  return outcome === undefined && episodeAgeMs < SIGN_OUT_RECOVERY_GRACE_MS;
}

/** How long a Claude `terminal_dialog` waits for recovery to classify it as a
 *  limit dialog (`limitsReached`) or rule it out (`faultsOver`) before raising
 *  a generic question alert (#2662, #4724). Matches `LIMIT_DIALOG_DECIDES_WITHIN_MS`. */
const LIMIT_DIALOG_DECIDES_WITHIN_MS = 30_000;

/** Whether a Claude `terminal_dialog` episode is held back from alerting as a
 *  generic question while recovery decides whether it is a usage-limit dialog
 *  (#2662, #4724). Only the alert waits; the display stays amber (`input`). */
export function dialogHeld(input: AgentTierInputs): boolean {
  const { hmux, faultOver, episodeAgeMs = 0 } = input;
  if (
    hmux?.lifecycle !== "running" ||
    hmux.attention !== "input_required" ||
    hmux.inputReason !== "terminal_dialog" ||
    faultOver === undefined ||
    matchedLimitReached(hmux, input.limitReached)
  ) {
    return false;
  }
  return (
    faultOutcome(input) === undefined &&
    episodeAgeMs < LIMIT_DIALOG_DECIDES_WITHIN_MS
  );
}

/** 스토어 원료 → 표시 상태 해석의 단일 어댑터. The attention watcher resolves
 *  every Agent through it, and every surface presents what the watcher
 *  resolved — 사본이 갈라지면 dot과 알림이 같은 세션을 다르게 읽는
 *  split-brain이 된다. */
export function resolveAgentState(input: AgentTierInputs): AgentDisplayState {
  const { heuristic, hmuxLiveness, hmux } = input;
  if (hmuxLiveness === "exited") return "exited";
  if (hmux?.lifecycle === "exited") return "exited";
  // An unavailable observation proves nothing about a live process, but an
  // exit the Host already reported stays one: every "exited" lifecycle the
  // store holds is a Host fact, unless the census sees the generation alive.
  if (input.hmuxObserved === false) {
    return heuristic === "exited" && hmuxLiveness !== "alive"
      ? "exited"
      : "unknown";
  }
  if (hmux) {
    if (hmux.lifecycle === "starting") return "connecting";
    // Recovery is about to start the conversation again on another account:
    // it reads as starting, and nobody is called for it. Once recovery cannot
    // move it, the sign-out is a wait for a person.
    if (signOutRecovery(input)) return "connecting";
    const base = hostActivityDisplayState(hmux);
    const state =
      ((base === "error" && hmux.turnFailure === undefined) ||
        (base === "input" && hmux.inputReason === "terminal_dialog")) &&
      matchedLimitReached(hmux, input.limitReached)
        ? "limit"
        : base;
    return faultHeld(input)
      ? "waiting"
      : recoveryAdjustedDisplayState(state, input.continuesAtMs);
  }
  const presented = heuristic ?? UNOBSERVED_AGENT_ACTIVITY;
  const fencedHeuristic =
    hmuxLiveness === "alive" &&
    (presented === "exited" || presented === "connecting")
      ? "waiting"
      : presented;
  if (fencedHeuristic === "exited") return "exited";
  if (fencedHeuristic === "connecting") return "connecting";
  return fencedHeuristic;
}

/** The state a surface presents for an agent: the attention watcher's
 * projection when it has one, otherwise the presentation lifecycle the store
 * holds, otherwise the unobserved default. The watcher projects every Agent,
 * and a Host-bound one this window does not observe as unknown, so the
 * default only fills the moment before its first projection.
 * useAgentDisplayState, the Spaces rows and native search all present
 * through this — the fallback chain is not spelled anywhere else. */
export function presentedAgentDisplayState(
  resolved: AgentDisplayState | undefined,
  activity: AgentActivity | undefined,
): AgentDisplayState {
  return resolved ?? activity ?? UNOBSERVED_AGENT_ACTIVITY;
}

/**
 * unread 에피소드 판정: Host-owned blocked 진입만 상태 전이에서 만든다.
 * Completion is a monotonic Host counter event, not a display-state guess.
 * unread = 에피소드 seq > ack seq (단조 시퀀스 — 시계 비교 금지).
 */
export function isAttentionTransition(
  prev: AgentDisplayState | undefined,
  next: AgentDisplayState,
): boolean {
  // error↔blocked는 표시만 다른 같은 사건이다 — 전이로 세지 않는다.
  const prevEq = prev === undefined ? undefined : attentionEquivalentState(prev);
  const nextEq = attentionEquivalentState(next);
  if (prevEq === nextEq) return false;
  return PERSON_WAIT_EPISODES.has(nextEq);
}
