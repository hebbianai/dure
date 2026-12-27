/** What a session's lifecycle and provider say, read once for every screen. Tested without Tauri or the DOM. */

import { type AgentDisplayState, isFailedDisplayState } from "@/lib/agents/agentStateModel";
import { presentedDisplayState } from "@/lib/hub/catalogDisplayState";
import type { SessionPresentation } from "@/lib/hub/sessionPresentation";

/**
 * The lifecycle axis: what filters, groups and counts read.
 *
 * `lifecycle` strings fold onto it once, here, rather than being re-read by
 * each screen. An unknown `lifecycle` is `unknown` — never "running": a
 * screen that claims a session it knows nothing about is running is one a
 * person will act on.
 */
export type RunState = "run" | "warn" | "blocked" | "done" | "unknown";

const LIFECYCLE_STATE: Record<string, RunState> = {
  ready: "run",
  running: "run",
  starting: "warn",
  restoring: "warn",
  degraded: "warn",
  blocked: "blocked",
  failed: "blocked",
  ended: "done",
  exited: "done",
  stopped: "done",
};

/**
 * `lifecycle` 문자열 하나를 표시 축으로.
 *
 * 세션 타입이 아니라 문자열을 받는 이유: 허브 경로의 세션(`HubProbeSession`)은
 * SSH 경로의 `RemoteSession`과 다른 모양인데, **같은 상태는 같은 색이어야
 * 한다.** 두 경로가 각자 이 표를 갖게 두면 한쪽에 `restoring`이 추가된 날 같은
 * 세션이 두 화면에서 다른 색으로 뜬다.
 */
export function lifecycleState(lifecycle: string): RunState {
  return LIFECYCLE_STATE[lifecycle.trim().toLowerCase()] ?? "unknown";
}

/** Since when a session's agent rests (#3928), for a screen that shows it
 * alone. A chat-owned agent's lifecycle is always `ready`, so its computer's
 * display state counts too; a crash says more than the rest does. */
export function sessionRestingSince(session: {
  readonly lifecycle: string;
  readonly failure?: unknown;
  readonly presentation?: Pick<SessionPresentation, "displayState" | "atLimit" | "restingSinceMs"> | null;
}): number | undefined {
  const shown = session.presentation ? presentedDisplayState(session.presentation) : undefined;
  // An agent whose last turn failed goes on showing that while it rests.
  const ended = lifecycleState(session.lifecycle) === "done" || shown === "exited" || isFailedDisplayState(shown);
  return ended && !session.failure ? session.presentation?.restingSinceMs : undefined;
}

/** The words for each display state, as translation keys. The dot and the info sheet both read it. */
export const RUN_STATE_LABEL: Readonly<Record<RunState, string>> = {
  run: "session.status.running",
  warn: "session.status.attention",
  blocked: "session.status.blocked",
  done: "common.exited",
  unknown: "session.status.unknown",
};

/**
 * The status mark a session the phone knows only by its lifecycle draws, in
 * the vocabulary the desktop shares (`@/lib/agents/agentStatusMark`), and so
 * the word that names it. Green means an agent the desktop reports at work, so
 * a session the phone knows only as running rests. Starting is a transition;
 * blocked or failed is a failure; ended is gone. `degraded` stands on its
 * own: the session's Host can no longer vouch for it, which is not the same
 * as starting. A lifecycle the phone does not know is unknown.
 */
const LIFECYCLE_DISPLAY: Readonly<Record<string, AgentDisplayState>> = {
  ready: "waiting",
  running: "waiting",
  starting: "connecting",
  restoring: "connecting",
  degraded: "unknown",
  blocked: "error",
  failed: "error",
  ended: "exited",
  exited: "exited",
  stopped: "exited",
};

export function lifecycleDisplayState(lifecycle: string): AgentDisplayState {
  return LIFECYCLE_DISPLAY[lifecycle.trim().toLowerCase()] ?? "unknown";
}

/** 알려진 제공자. 색을 붙일 수 있는 것만 이름을 가진다. */
export type AgentKind = "claude" | "codex" | "kimi" | "other";

/**
 * `provider_id`에서 에이전트 종류를 읽는다.
 *
 * 부분 문자열 매칭인 이유: 제공자 id는 `claude-code`, `local-shell`처럼 접미사를
 * 갖고 오며 그 접미사는 우리 것이 아니다. 정확히 일치를 요구하면 제공자가
 * 이름을 조금 바꾼 날 색이 조용히 사라진다.
 *
 * 다만 `other`가 기본값이고 색은 회색이다 — 모르는 제공자를 claude 색으로
 * 그리면 화면이 틀린 사실을 주장한다.
 */
export function agentKind(providerId: string): AgentKind {
  const id = providerId.trim().toLowerCase();
  if (id.includes("claude")) return "claude";
  if (id.includes("codex") || id.includes("openai")) return "codex";
  if (id.includes("kimi")) return "kimi";
  return "other";
}
