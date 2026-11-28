import { describe, expect, it } from "vitest";
import {
  type ProviderRowAccountDeps,
  switchProviderRowAccount,
} from "@/lib/terminal/terminalProviderAccountSwitch";

function deps() {
  const calls: string[] = [];
  const value: ProviderRowAccountDeps = {
    switchAgentCredential: async (id, accountId, panelId) => {
      calls.push(`agent-credential:${id}:${accountId}:${panelId}`);
    },
    setActiveAccount: (provider, accountId) =>
      calls.push(`active-account:${provider}:${accountId ?? "null"}`),
  };
  return { value, calls };
}

describe("switchProviderRowAccount", () => {
  it("에이전트는 실행 중 runtime의 credential을 전환한다", async () => {
    const d = deps();
    await switchProviderRowAccount(
      { key: "agent:a1", agentId: "a1", provider: "claude" },
      "acc",
      d.value,
    );
    expect(d.calls).toEqual(["agent-credential:a1:acc:agent:a1"]);
  });

  it.each(["pane-neutral", "launcher:historical", "agent:someone-else"])(
    "keeps the actual pane %s separate from its Agent target",
    async (key) => {
      const d = deps();
      await switchProviderRowAccount(
        { key, agentId: "a1", provider: "claude" }, "acc", d.value,
      );
      expect(d.calls).toEqual([`agent-credential:a1:acc:${key}`]);
    },
  );

  it("터미널은 프로바이더의 활성 계정을 바꾼다 — 세션별 계정 개념이 없다", async () => {
    const d = deps();
    await switchProviderRowAccount(
      { key: "pane-terminal", provider: "claude" },
      "acc",
      d.value,
    );
    expect(d.calls).toEqual(["active-account:claude:acc"]);
  });

  it("'기본'(null)은 활성 계정을 비운다", async () => {
    const d = deps();
    await switchProviderRowAccount(
      { key: "pane-terminal", provider: "claude" },
      null,
      d.value,
    );
    expect(d.calls).toEqual(["active-account:claude:null"]);
  });

  it("leaves a row with neither an Agent nor a provider unchanged", async () => {
    const d = deps();
    expect(
      await switchProviderRowAccount({ key: "pane-shell" }, "acc", d.value),
    ).toBe(false);
    expect(d.calls).toEqual([]);
  });
});
