/** A failed turn in an agent's own chat (`agentChatView.ts`). */

import type { TurnFailureDetail } from "@/lib/agents/chat/turnFailureReason";
import type { AgentChatRecovery, AgentChatTurnFailure } from "./agentChat";
import { element, withMessageLang } from "./dom";
import { t } from "./i18n";

export function detailText(detail: TurnFailureDetail): string {
  return typeof detail === "string" ? detail : t(detail.key, detail.vars);
}

/** What each recovery a failed turn offers is called. */
const RECOVERY_LABELS: Record<AgentChatRecovery["kind"], string> = {
  retry: "chat.retry",
};

/**
 * A failed turn the computer said why of, as the desktop draws it: Dure's
 * sentence first, the provider's own words quieter beneath it, and what the
 * phone can do about it. `resets`: when the limit that stopped it resets.
 */
export function failureRow(
  failure: AgentChatTurnFailure,
  recover: (recovery: AgentChatRecovery) => void,
  onRemove?: () => void,
  resets?: string,
): HTMLElement {
  const block = element("div", `agent-chat__failure${failure.atLimit ? " agent-chat__failure--limit" : ""}`);
  block.append(element("p", "agent-chat__failure-sentence", t(failure.copy)));
  // In place of the provider's words, as on the desktop: they may name another time.
  if (resets) {
    block.append(element("p", "agent-chat__failure-detail", resets));
  } else if (failure.detail) {
    const detail = detailText(failure.detail);
    block.append(withMessageLang(element("p", "agent-chat__failure-detail", detail), detail));
  }
  if (failure.recoveries.length > 0 || onRemove) {
    const actions = element("div", "agent-chat__failure-actions");
    for (const recovery of failure.recoveries) {
      const button = element("button", "chat__meta-action", t(RECOVERY_LABELS[recovery.kind]));
      button.type = "button";
      button.addEventListener("click", () => recover(recovery));
      actions.append(button);
    }
    if (onRemove) {
      const removeButton = element("button", "chat__meta-action chat__meta-action--destructive", t("agentRemove.action"));
      removeButton.type = "button";
      removeButton.addEventListener("click", () => onRemove());
      actions.append(removeButton);
    }
    block.append(actions);
  }
  return block;
}
