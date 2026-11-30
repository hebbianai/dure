import { beforeEach, describe, expect, it } from "vitest";
import {
  createStandaloneOnce,
  resetStandaloneCreateTracking,
} from "@/lib/hmux/standalone/hmuxStandaloneRollout";

beforeEach(() => {
  resetStandaloneCreateTracking();
});

describe("생성 요청 합치기", () => {
  it("같은 자리의 동시 요청은 한 번만 만든다 — StrictMode 이중 마운트 방지", async () => {
    let runs = 0;
    const create = () => {
      runs += 1;
      return Promise.resolve(`session-${runs}`);
    };

    const [first, second] = await Promise.all([
      createStandaloneOnce("term-desktop-1", create),
      createStandaloneOnce("term-desktop-1", create),
    ]);

    expect(runs).toBe(1);
    expect(first).toBe("session-1");
    expect(second).toBe("session-1");
  });

  it("자리가 다르면 각각 만든다 — 분할은 클릭마다 새 pane", async () => {
    let runs = 0;
    const create = () => {
      runs += 1;
      return Promise.resolve(runs);
    };

    await Promise.all([
      createStandaloneOnce("term-a", create),
      createStandaloneOnce("term-b", create),
    ]);

    expect(runs).toBe(2);
  });

  it("생성이 실패하면 기록을 비워 다시 시도할 수 있다", async () => {
    let runs = 0;
    const failing = () => {
      runs += 1;
      return Promise.reject(new Error("host unavailable"));
    };

    await expect(createStandaloneOnce("term-x", failing)).rejects.toThrow("host unavailable");
    await expect(createStandaloneOnce("term-x", failing)).rejects.toThrow("host unavailable");
    expect(runs).toBe(2);
  });
});
