// 에이전트 표시 상태 모델의 순수 로직 — 결정표와 검증만.
// zustand/Tauri 없이 vitest로 검증 가능해야 한다.
//
// 중재 원칙(hmux 아키텍처 불변식):
// - Hmux 세션의 lifecycle/activity는 exact attachment로 들어온 Host 권위다.
// - agentActivity is presentation-only lifecycle evidence while an exact Host
//   projection is unavailable; it never invents semantic attention or done.

import type { SignedOutSwitch } from "@/lib/agents/accountRecoveryContract";
import type { AgentInputReason } from "@/lib/agents/inputReason";
import type { AgentStartupGate } from "@/lib/agents/startupGate";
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
  | "input"
  | "signedOut"
  | "blocked"
  | "waiting"
  | "exited";

/** 알림·unread 에피소드 계층의 등가 상태 — input/error는 기존 blocked
 * 에피소드 정책을 그대로 쓴다. 표시만 분리해 정상 입력 대기와 실제 승인·오류를
 * 같은 빨간 점으로 오해하지 않게 한다. A sign-out is its own episode: whatever
 * wait came before it, being signed out is news to the person. */
export function attentionEquivalentState(
  state: AgentDisplayState,
): Exclude<AgentDisplayState, "error" | "input"> {
  return state === "error" || state === "input" ? "blocked" : state;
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
    "activity" | "attention" | "startupGate" | "backgroundWork"
  >,
): Extract<
  AgentDisplayState,
  "working" | "waiting" | "error" | "input" | "signedOut" | "blocked"
> {
  switch (runtime.attention) {
    case "error":
      return "error";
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
   * and chat runtimes omit it. */
  attentionSinceUnixMs?: number;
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
  /** How long this window has watched the Host's current sign-out episode;
   * absent when it has only just seen it. */
  signOutAgeMs?: number;
  /** When the agent's backend recovery continues it by itself after its usage
   * limit resets, while it waits for that. */
  continuesAtMs?: number;
  /** The agent rests, and its last turn had failed (#3928). */
  restsAfterFailure?: true;
}

/** While automatic account recovery waits for a usage limit's reset, an
 * error reads as waiting rather than as a failure needing the person. */
export function recoveryAdjustedDisplayState(
  state: AgentDisplayState,
  continuesAtMs: number | undefined,
): AgentDisplayState {
  return state === "error" && continuesAtMs !== undefined ? "waiting" : state;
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

/** The state shown for what the resolver read: an agent whose last turn failed
 * still shows that while it rests (#3928). What happened stays the exit, so
 * the rest calls nobody a second time. */
export function shownAgentState(
  state: AgentDisplayState,
  restsAfterFailure: true | undefined,
): AgentDisplayState {
  return restsAfterFailure && (state === "exited" || state === "unknown") ? "error" : state;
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
  signOutAgeMs = 0,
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
  return signOutAgeMs < SIGN_OUT_RECOVERY_GRACE_MS ? "promised" : undefined;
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
    return signOutRecovery(input)
      ? "connecting"
      : recoveryAdjustedDisplayState(
          hostActivityDisplayState(hmux),
          input.continuesAtMs,
        );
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
