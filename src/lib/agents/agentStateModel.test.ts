import { describe, expect, it } from "vitest";
import {
  presentedAgentDisplayState,
  shownAgentState,
  UNOBSERVED_AGENT_ACTIVITY,
  type AgentDisplayState,
  hostTurnRuns,
  isAttentionTransition,
  resolveAgentState,
  SIGN_OUT_RECOVERY_GRACE_MS,
} from "@/lib/agents/agentStateModel";

/** A Host stopped at its expired sign-in in terminal epoch-1. */
const SIGNED_OUT = {
  terminalEpoch: "epoch-1",
  lifecycle: "running",
  activity: "waiting",
  attention: "input_required",
  attentionId: "attention-7",
  startupGate: "login",
} as const;

describe("hostTurnRuns", () => {
  it("is the provider's own turn: working, and not only on background work", () => {
    expect(hostTurnRuns({ activity: "working" })).toBe(true);
    expect(hostTurnRuns({ activity: "waiting" })).toBe(false);
  });

  /** A lead whose turn ended with child agents, shells, monitors or a
   * scheduled wakeup still running reads working for hours; the Host
   * admits a prompt there as at an idle prompt (#1203). */
  it("is over when only background work runs after the turn ended", () => {
    expect(hostTurnRuns({ activity: "working", backgroundWork: true })).toBe(
      false,
    );
    expect(hostTurnRuns({ activity: "waiting", backgroundWork: true })).toBe(
      false,
    );
  });
});

describe("resolveAgentState — 결정표", () => {
  // [heuristic, Host projection, expected]
  const table: [
    string,
    Parameters<typeof resolveAgentState>[0],
    AgentDisplayState,
  ][] = [
    // Hmux Host projection이 있으면 legacy 사망/연결 휴리스틱보다 우선
    [
      "hmux working beats a stale legacy exit",
      {
        heuristic: "exited",
        hmux: { lifecycle: "running", activity: "working", attention: "none" },
      },
      "working",
    ],
    [
      "hmux waiting beats a stale legacy connecting state",
      {
        heuristic: "connecting",
        hmux: { lifecycle: "running", activity: "waiting", attention: "none" },
      },
      "waiting",
    ],
    [
      "hmux starting owns its connecting state",
      {
        heuristic: "waiting",
        hmux: { lifecycle: "starting", activity: "waiting", attention: "none" },
      },
      "connecting",
    ],
    [
      "hmux exited owns lifecycle",
      {
        heuristic: "waiting",
        hmux: { lifecycle: "exited", activity: "waiting", attention: "none" },
      },
      "exited",
    ],
    ["connecting passes through", { heuristic: "connecting" }, "connecting"],
    [
      "hmux working owns semantic activity",
      {
        heuristic: "waiting",
        hmux: { lifecycle: "running", activity: "working", attention: "none" },
      },
      "working",
    ],
    [
      "a turn that ended with background work left waits",
      {
        heuristic: "working",
        hmux: {
          lifecycle: "running",
          activity: "working",
          attention: "none",
          backgroundWork: true,
        },
      },
      "waiting",
    ],
    [
      "hmux approval attention → blocked",
      {
        heuristic: "waiting",
        hmux: { lifecycle: "running", activity: "waiting", attention: "approval_required" },
      },
      "blocked",
    ],
    [
      "hmux input attention → input",
      {
        heuristic: "waiting",
        hmux: { lifecycle: "running", activity: "waiting", attention: "input_required" },
      },
      "input",
    ],
    [
      "hmux input attention at the sign-in gate → signedOut",
      {
        heuristic: "waiting",
        hmux: {
          lifecycle: "running",
          activity: "waiting",
          attention: "input_required",
          startupGate: "login",
        },
      },
      "signedOut",
    ],
    [
      "a sign-out that account recovery moves → connecting",
      { heuristic: "waiting", hmux: SIGNED_OUT, signedOutSwitch: { terminalEpoch: "epoch-1" } },
      "connecting",
    ],
    [
      "a sign-out recovery promised but has not taken within its grace → connecting",
      {
        heuristic: "waiting",
        hmux: SIGNED_OUT,
        signedOutSwitch: { terminalEpoch: "epoch-1" },
        episodeAgeMs: SIGN_OUT_RECOVERY_GRACE_MS - 1,
      },
      "connecting",
    ],
    [
      // #976 review: the owner declined it, or never saw it.
      "a sign-out recovery still has not taken once its grace ended → signedOut",
      {
        heuristic: "waiting",
        hmux: SIGNED_OUT,
        signedOutSwitch: { terminalEpoch: "epoch-1" },
        episodeAgeMs: SIGN_OUT_RECOVERY_GRACE_MS,
      },
      "signedOut",
    ],
    [
      "a sign-out recovery's attempt took moves however long it takes → connecting",
      {
        heuristic: "waiting",
        hmux: SIGNED_OUT,
        signedOutSwitch: { terminalEpoch: "epoch-1", movingAttentionId: "attention-7" },
        episodeAgeMs: SIGN_OUT_RECOVERY_GRACE_MS * 10,
      },
      "connecting",
    ],
    [
      "an attempt that took an earlier episode leaves this one its grace only",
      {
        heuristic: "waiting",
        hmux: SIGNED_OUT,
        signedOutSwitch: { terminalEpoch: "epoch-1", movingAttentionId: "attention-6" },
        episodeAgeMs: SIGN_OUT_RECOVERY_GRACE_MS,
      },
      "signedOut",
    ],
    [
      "a sign-out in the episode recovery's last attempt stopped on → signedOut",
      {
        heuristic: "waiting",
        hmux: SIGNED_OUT,
        signedOutSwitch: { terminalEpoch: "epoch-1", stoppedAttentionId: "attention-7" },
      },
      "signedOut",
    ],
    [
      "a sign-out in a terminal recovery does not watch → signedOut",
      { heuristic: "waiting", hmux: SIGNED_OUT, signedOutSwitch: { terminalEpoch: "epoch-0" } },
      "signedOut",
    ],
    [
      "a question is a person's, whatever recovery would move",
      {
        heuristic: "waiting",
        hmux: { ...SIGNED_OUT, startupGate: undefined, attentionId: "question-1" },
        signedOutSwitch: { terminalEpoch: "epoch-1" },
      },
      "input",
    ],
    [
      // 표시 상태는 error로 분리한다(blocked=승인 필요, error=고장 — 대응이
      // 정반대). 알림/에피소드 계층은 attentionEquivalentState로 blocked 취급.
      "hmux error attention → error",
      {
        heuristic: "waiting",
        hmux: { lifecycle: "running", activity: "waiting", attention: "error" },
      },
      "error",
    ],
    [
      "hmux idle → waiting",
      {
        heuristic: "waiting",
        hmux: { lifecycle: "running", activity: "waiting", attention: "none" },
      },
      "waiting",
    ],
    // Host projection이 아직 없으면 presentation lifecycle만 사용한다.
    ["heuristic working", { heuristic: "working" }, "working"],
    ["heuristic waiting", { heuristic: "waiting" }, "waiting"],
    // An unavailable observation is not proof of exit; an exit the Host
    // already reported is, unless the census sees the generation alive.
    [
      "an unavailable observation with nothing recorded is unknown",
      { hmuxObserved: false },
      "unknown",
    ],
    [
      "an unavailable observation of a working agent is unknown",
      { heuristic: "working", hmuxObserved: false },
      "unknown",
    ],
    [
      "an unavailable observation keeps the Host's recorded exit",
      { heuristic: "exited", hmuxObserved: false },
      "exited",
    ],
    [
      "a census that sees the generation alive fences a recorded exit",
      { heuristic: "exited", hmuxObserved: false, hmuxLiveness: "alive" },
      "unknown",
    ],
    [
      "an error waiting on automatic account recovery reads as waiting",
      {
        hmux: {
          lifecycle: "running",
          activity: "waiting",
          attention: "error",
        },
        continuesAtMs: 9_000,
      },
      "waiting",
    ],
    [
      "a usage-limit stop resolves to limit, not error",
      {
        hmux: {
          lifecycle: "running",
          activity: "waiting",
          attention: "error",
          turnFailure: "usage_limit",
        },
      },
      "limit",
    ],
    [
      "a rate-limit stop resolves to limit, not error",
      {
        hmux: {
          lifecycle: "running",
          activity: "waiting",
          attention: "error",
          turnFailure: "rate_limit",
        },
      },
      "limit",
    ],
    [
      "a provider error stays error",
      {
        hmux: {
          lifecycle: "running",
          activity: "waiting",
          attention: "error",
          turnFailure: "provider_error",
        },
      },
      "error",
    ],
    [
      "a matching backend limitReached upgrades an unnamed error to limit",
      {
        hmux: {
          terminalEpoch: "epoch-1",
          lifecycle: "running",
          activity: "waiting",
          attention: "error",
          attentionId: "err-4",
        },
        limitReached: {
          terminalEpoch: "epoch-1",
          attentionId: "err-4",
        },
      },
      "limit",
    ],
    [
      "a stale limitReached from an earlier episode leaves error alone",
      {
        hmux: {
          terminalEpoch: "epoch-1",
          lifecycle: "running",
          activity: "waiting",
          attention: "error",
          attentionId: "err-5",
        },
        limitReached: {
          terminalEpoch: "epoch-1",
          attentionId: "err-4",
        },
      },
      "error",
    ],
    [
      "a Claude terminal_dialog matched in limitReached resolves as limit (#4724)",
      {
        hmux: {
          terminalEpoch: "epoch-1",
          lifecycle: "running",
          activity: "waiting",
          attention: "input_required",
          attentionId: "dialog-1",
          inputReason: "terminal_dialog",
        },
        limitReached: {
          terminalEpoch: "epoch-1",
          attentionId: "dialog-1",
        },
      },
      "limit",
    ],
    [
      "a stale limitReached leaves a terminal_dialog as input (#4724)",
      {
        hmux: {
          terminalEpoch: "epoch-1",
          lifecycle: "running",
          activity: "waiting",
          attention: "input_required",
          attentionId: "dialog-2",
          inputReason: "terminal_dialog",
        },
        limitReached: {
          terminalEpoch: "epoch-1",
          attentionId: "dialog-1",
        },
      },
      "input",
    ],
    [
      "an explicit provider_error is not overridden by limitReached",
      {
        hmux: {
          terminalEpoch: "epoch-1",
          lifecycle: "running",
          activity: "waiting",
          attention: "error",
          attentionId: "err-4",
          turnFailure: "provider_error",
        },
        limitReached: {
          terminalEpoch: "epoch-1",
          attentionId: "err-4",
        },
      },
      "error",
    ],
    [
      "a limit waiting on automatic account recovery reads as waiting",
      {
        hmux: {
          lifecycle: "running",
          activity: "waiting",
          attention: "error",
          turnFailure: "usage_limit",
        },
        continuesAtMs: 9_000,
      },
      "waiting",
    ],
    [
      "an approval or question still needs the person even while a recovery wait is recorded",
      {
        hmux: {
          lifecycle: "running",
          activity: "waiting",
          attention: "approval_required",
        },
        continuesAtMs: 9_000,
      },
      "blocked",
    ],
    [
      "an agent nobody observes presents the unobserved default",
      {},
      UNOBSERVED_AGENT_ACTIVITY,
    ],
  ];

  for (const [name, input, expected] of table) {
    it(name, () => {
      expect(resolveAgentState(input)).toBe(expected);
    });
  }
});

describe("isAttentionTransition — unread 에피소드 결정표", () => {
  const table: [AgentDisplayState | undefined, AgentDisplayState, boolean][] = [
    ["working", "input", true],
    ["working", "blocked", true],
    ["waiting", "blocked", true],
    ["working", "waiting", false], // presentation state is not completion authority
    [undefined, "waiting", false],
    ["blocked", "blocked", false], // 같은 상태 반복은 새 에피소드 아님
    ["input", "input", false],
    ["input", "blocked", false], // 표시만 다르고 같은 attention 사건
    ["blocked", "input", false],
    ["waiting", "working", false],
    ["working", "exited", false], // 종료는 별도 알림 경로
    ["working", "connecting", false],
    // error and limit share the blocked episode family — only their mark differs.
    ["working", "error", true],
    ["working", "limit", true],
    ["blocked", "error", false], // 같은 사건의 표시 변형은 재알림 아님
    ["error", "blocked", false],
    ["error", "limit", false],
    ["limit", "error", false],
    ["blocked", "limit", false],
    ["limit", "blocked", false],
  ];
  for (const [prev, next, expected] of table) {
    it(`${prev ?? "∅"} → ${next} = ${expected}`, () => {
      expect(isAttentionTransition(prev, next)).toBe(expected);
    });
  }
});

describe("presentedAgentDisplayState", () => {
  it("prefers the watcher's projection over the presentation lifecycle", () => {
    expect(presentedAgentDisplayState("blocked", "working")).toBe("blocked");
  });

  it("falls back to the lifecycle the store holds before the first projection", () => {
    expect(presentedAgentDisplayState(undefined, "connecting")).toBe("connecting");
  });

  it("presents an agent nobody has observed as the one unobserved default", () => {
    expect(presentedAgentDisplayState(undefined, undefined)).toBe(
      UNOBSERVED_AGENT_ACTIVITY,
    );
    expect(UNOBSERVED_AGENT_ACTIVITY).toBe("exited");
  });

  it("preserves limit vs error on resting agents via shownAgentState (#4724)", () => {
    expect(shownAgentState("exited", "limit")).toBe("limit");
    expect(shownAgentState("unknown", "limit")).toBe("limit");
    expect(shownAgentState("exited", true)).toBe("error");
    expect(shownAgentState("working", "limit")).toBe("working");
  });
});

describe("resolveAgentState", () => {
  it("prefers hmux semantic state over heuristic", () => {
    expect(
      resolveAgentState({
        heuristic: "waiting",
        hmux: { lifecycle: "running", activity: "waiting", attention: "approval_required" },
      }),
    ).toBe("blocked");
  });

  it("uses presentation lifecycle while no Host projection exists", () => {
    expect(
      resolveAgentState({
        heuristic: "working",
      }),
    ).toBe("working");
  });
});
