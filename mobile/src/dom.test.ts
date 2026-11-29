import { afterEach, describe, expect, it, vi } from "vitest";
import { agentDot, lifecycleDot, paintedBackground, serverDot } from "./dom";
import { DEFAULT_SETTINGS_PREFERENCES, saveSettingsPreferences } from "./settingsPreferences";

describe("localized status announcements", () => {
  afterEach(() => localStorage.clear());

  it("names each lifecycle's mark by the state it draws, in the current language", () => {
    for (const [language, labels] of [
      ["en", ["Waiting for response", "Connecting", "Status unavailable", "Error", "Exited", "Status unavailable"]],
      ["ko", ["응답 대기", "연결 중", "상태 확인 불가", "오류", "종료됨", "상태 확인 불가"]],
    ] as const) {
      saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
      expect((["running", "starting", "degraded", "failed", "exited", "something-new"] as const)
        .map(lifecycle => lifecycleDot(lifecycle).getAttribute("aria-label"))).toEqual(labels);
    }
  });
});

describe("lifecycleDot", () => {
  it("draws a lifecycle with the shared status mark and never as work", () => {
    const look = (lifecycle: string) => {
      const { agentTone, agentFill, agentMotion } = lifecycleDot(lifecycle).dataset;
      return [agentTone, agentFill, agentMotion];
    };
    // Green and breathing belong to an agent the desktop reports at work;
    // a session the phone only knows as running rests.
    expect(look("running")).toEqual(["rest", "solid", "still"]);
    expect(look("starting")).toEqual(["neutral", "half", "pulse"]);
    expect(look("degraded")).toEqual(["neutral", "solid", "still"]);
    expect(look("failed")).toEqual(["danger", "solid", "still"]);
    expect(look("exited")).toEqual(["neutral", "hollow", "still"]);
  });
});

describe("agentDot", () => {
  it("joins a working mark to the breath already under way, so a rebuilt row does not restart it", () => {
    const now = vi.spyOn(performance, "now").mockReturnValue(4_000);
    const dot = agentDot("working");
    expect(dot.style.getPropertyValue("--agent-status-breath-delay")).toBe("-1200ms");
    expect(dot.style.getPropertyValue("--agent-status-breath-period")).toBe("2800ms");
    expect(agentDot("waiting").style.getPropertyValue("--agent-status-breath-delay")).toBe("");
    now.mockRestore();
  });
});

describe("serverDot", () => {
  afterEach(() => localStorage.clear());

  it("keeps an SSH server's reachability apart from the agent status marks", () => {
    const reachable = serverDot(true);
    expect(reachable.className).toBe("connection-dot");
    expect(reachable.dataset.tone).toBe("run");
    expect(reachable.dataset.agentTone).toBeUndefined();
    expect(serverDot(false).dataset.tone).toBe("muted");
  });

  it("names whether the server answers, in the current language", () => {
    for (const [language, labels] of [
      ["en", ["Connected", "Disconnected"]],
      ["ko", ["연결됨", "연결 끊김"]],
    ] as const) {
      saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language });
      expect([true, false].map(reachable => serverDot(reachable).getAttribute("aria-label")))
        .toEqual(labels);
    }
  });
});

/**
 * 터미널 표면은 자기 배경을 따로 칠하면 안 된다.
 *
 * 호스트에는 이미 시안의 pane 색과 16px 안쪽 여백이 있다. 표면이 다른 색을
 * 칠하면 그 여백에서 두 색이 만나고, **터미널 둘레에 테두리가 그려진 것처럼**
 * 보인다. 그래서 색의 주인은 스타일시트 하나이고, 표면은 받은 노드에 묻는다.
 */
describe("paintedBackground", () => {
  it("칠해져 있으면 그 색을 준다", () => {
    const node = document.createElement("div");
    node.style.background = "rgb(36, 36, 36)";
    document.body.append(node);

    expect(paintedBackground(node)).toBe("rgb(36, 36, 36)");

    node.remove();
  });

  it("칠해져 있지 않으면 아무것도 주지 않는다", () => {
    const node = document.createElement("div");
    document.body.append(node);

    // 투명한 노드를 색으로 읽으면 표면이 검정 위에 검정을 칠하게 된다.
    expect(paintedBackground(node)).toBeUndefined();

    node.remove();
  });
});
