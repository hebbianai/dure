import { describe, expect, it } from "vitest";
import vectors from "../../crates/dure-app/phone-hub/testdata/context-usage-v1.json";
import { mergeNewest, mergeOlder } from "./agentChat";
import type { AgentChatTimeline } from "./agentChatTimelineWire";
import { contextUsage } from "./contextUsage";
import { DEFAULT_SETTINGS_PREFERENCES, saveSettingsPreferences } from "./settingsPreferences";

function page(used_tokens?: number): AgentChatTimeline {
  return {
    provider_id: "codex", history_complete: false, latest: 100, older: 41, pending: [], queued: [],
    items: [{ kind: "tool", sequence: 41, name: "Read", state: "completed" }],
    ...(used_tokens === undefined ? {} : { context_usage: { used_tokens, capacity_tokens: 200000 } }),
  };
}

describe("conversation context", () => {
  it.each(vectors)("matches desktop for $usedTokens of $capacityTokens", ({ usedTokens, capacityTokens, expected }) => {
    const usage = contextUsage({
      ...page(),
      context_usage: { used_tokens: usedTokens, capacity_tokens: capacityTokens },
    });
    if (expected) expect(usage).toMatchObject(expected);
    else expect(usage).toBeUndefined();
  });

  it("names the conversation in Korean", () => {
    saveSettingsPreferences({ ...DEFAULT_SETTINGS_PREFERENCES, language: "ko" });
    try {
      expect(contextUsage(page(124000))).toMatchObject({
        title: "컨텍스트 62% 사용", label: "컨텍스트", detail: "62% 사용 · 200k 중 124k 토큰",
      });
    } finally {
      saveSettingsPreferences(DEFAULT_SETTINGS_PREFERENCES);
    }
  });

  it("omits older computers, unrelated providers and broken readings", () => {
    expect(contextUsage(undefined)).toBeUndefined();
    expect(contextUsage(page())).toBeUndefined();
    expect(contextUsage({ ...page(170000), provider_id: "other" })).toBeUndefined();
    for (const context_usage of [null, {}, [], { used_tokens: NaN, capacity_tokens: 200000 },
      { used_tokens: 1, capacity_tokens: 2 ** 53 }]) {
      expect(contextUsage({ ...page(), context_usage })).toBeUndefined();
    }
  });

  it("does not keep the previous conversation, carry a reading off the tail or revive it from older rows", () => {
    const first = page(170000);
    const missed = { ...page(), latest: 200, older: 141, items: [{ ...page().items[0]!, sequence: 141 }] };
    expect(contextUsage(first)?.percent).toBe(85);
    expect(contextUsage(mergeNewest(first, page()))).toBeUndefined();
    expect(contextUsage(mergeNewest(first, missed))).toBeUndefined();
    expect(contextUsage(mergeOlder(missed, first))).toBeUndefined();
    expect(contextUsage(mergeNewest(first, page(24000)))?.percent).toBe(12);
  });
});
