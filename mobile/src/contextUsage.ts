import type { AgentChatTimeline } from "./agentChatTimelineWire";
import { t } from "./i18n";

// Keep the desktop's precision and unit rollover (context-usage-v1.json).
function tokens(count: number): string {
  if (count < 1000) return String(count);
  const units = ["k", "M", "B", "T"];
  for (const [index, unit] of units.entries()) {
    const n = Number((count / 1000 ** (index + 1)).toFixed(Math.min(index, 2)));
    if (n < 1000 || unit === "T") return `${n}${unit}`;
  }
  return String(count);
}

export function reportsContext(provider: string): boolean {
  return provider === "codex" || provider === "claude";
}

// The hub checks the unfiltered rows. Never fill in a missing reading from
// older messages: a skipped row could be a compaction or a model change.
export function contextUsage(page?: Pick<AgentChatTimeline, "provider_id" | "context_usage">) {
  if (!page || !reportsContext(page.provider_id)) return;
  const value = page.context_usage;
  if (!value || typeof value !== "object" || Array.isArray(value)) return;
  const { used_tokens: count, capacity_tokens: limit } = value as Record<string, unknown>;
  if (typeof count !== "number" || !Number.isSafeInteger(count) || count < 0 ||
      typeof limit !== "number" || !Number.isSafeInteger(limit) || limit <= 0) return;
  const fraction = count / limit;
  const percent = Math.min(100, Math.round(fraction * 100));
  const used = tokens(count);
  const capacity = tokens(limit);
  return {
    percent, used, capacity, warning: fraction >= 0.8,
    title: t("agentChat.contextUsed", { percent }),
    label: t("agentChat.context"),
    detail: t("agentChat.contextTokens", { percent, used, capacity }),
  };
}
