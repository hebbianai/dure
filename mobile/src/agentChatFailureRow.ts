/** A failed turn in an agent's own chat (`agentChatView.ts`). */

import type { TurnFailureDetail } from "@/lib/agents/chat/turnFailureReason";
import type { AgentChatRecovery, AgentChatTurnFailure } from "./agentChat";
import { element, withMessageLang } from "./dom";
import { choiceButtons, type GoesOn } from "./goesOn";
import { t } from "./i18n";
import type { RequestPresses } from "./requestPress";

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
 * `past`: the conversation went on after it, so it asks nothing of anybody.
 */
export function failureRow(
  failure: AgentChatTurnFailure,
  recover: (recovery: AgentChatRecovery) => void,
  onRemove?: () => void,
  resets?: string,
  past = false,
): HTMLElement {
  const look = past ? " agent-chat__failure--quiet" : failure.atLimit ? " agent-chat__failure--limit" : "";
  const block = element("div", `agent-chat__failure${look}`);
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

/** A turn that a passing fault cut off, while Dure goes on by itself (#4529):
 * a quiet line in the failure's place, with the two choices once there is a
 * wait to choose about. */
export function goesOnRow({ words, choice }: GoesOn, presses: RequestPresses): HTMLElement {
  const block = element("div", "agent-chat__failure agent-chat__failure--quiet");
  const line = element("p", "agent-chat__failure-sentence", words);
  line.setAttribute("role", "status");
  block.append(line);
  if (choice) {
    if (choice.problem) {
      const problem = element("p", "agent-chat__failure-problem", choice.problem);
      problem.setAttribute("role", "alert");
      block.append(problem);
    }
    const actions = element("div", "agent-chat__failure-actions");
    actions.append(...choiceButtons(choice, presses, () => "chat__meta-action"));
    block.append(actions);
  }
  return block;
}
