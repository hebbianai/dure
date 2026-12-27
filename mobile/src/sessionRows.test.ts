import { describe, expect, it } from "vitest";
import { agentKind, lifecycleState, sessionRestingSince } from "./sessionRows";

describe("lifecycleState", () => {
  it("종료된 세션과 살아 있는 세션을 다른 축으로 접는다", () => {
    expect(lifecycleState("ready")).toBe("run");
    expect(lifecycleState("starting")).toBe("warn");
    expect(lifecycleState("failed")).toBe("blocked");
    expect(lifecycleState("ended")).toBe("done");
  });

  it("대소문자와 공백에 흔들리지 않는다", () => {
    expect(lifecycleState(" READY ")).toBe("run");
  });

  /**
   * 이게 이 함수에서 가장 중요한 성질이다. 모르는 lifecycle을 초록으로 떨어뜨리면
   * 화면이 "실행 중"이라고 주장하고, 사람은 그 화면을 보고 판단한다. 새 상태가
   * 프로토콜에 생기는 날 이 테스트가 아니라 화면이 먼저 거짓말하게 두지 않는다.
   */
  it("모르는 lifecycle은 실행 중으로 위장하지 않는다", () => {
    expect(lifecycleState("quantum-superposition")).toBe("unknown");
    expect(lifecycleState("")).toBe("unknown");
  });
});

describe("sessionRestingSince", () => {
  it("says it of an ended session or a resting Chat, never of a crash or one at work", () => {
    const presentation = { restingSinceMs: 7 };
    expect(sessionRestingSince({ lifecycle: "exited", presentation })).toBe(7);
    expect(sessionRestingSince({ lifecycle: "ready", presentation: { ...presentation, displayState: "exited" } })).toBe(7);
    expect(sessionRestingSince({ lifecycle: "ready", presentation: { ...presentation, displayState: "error" } })).toBe(7);
    expect(sessionRestingSince({ lifecycle: "ready", presentation: { ...presentation, displayState: "error", atLimit: true } })).toBe(7);
    expect(sessionRestingSince({ lifecycle: "ready", presentation })).toBeUndefined();
    expect(sessionRestingSince({ lifecycle: "exited", failure: { code: "unexpected_exit" }, presentation })).toBeUndefined();
    expect(sessionRestingSince({ lifecycle: "exited" })).toBeUndefined();
  });
});

describe("agentKind", () => {
  it("접미사가 붙은 제공자 id도 알아본다", () => {
    expect(agentKind("claude-code")).toBe("claude");
    expect(agentKind("codex-cli")).toBe("codex");
    expect(agentKind("openai-responses")).toBe("codex");
    expect(agentKind("kimi-k2")).toBe("kimi");
  });

  /** 모르는 제공자를 claude 색으로 그리면 화면이 틀린 사실을 주장한다. */
  it("모르는 제공자는 알려진 에이전트를 사칭하지 않는다", () => {
    expect(agentKind("local-shell")).toBe("other");
    expect(agentKind("")).toBe("other");
  });
});
