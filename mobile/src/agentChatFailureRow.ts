/** A failed turn in an agent's own chat (`agentChatView.ts`). */

import type { TurnFailureDetail } from "@/lib/agents/chat/turnFailureReason";
import { type AgentChatRecovery, type AgentChatTurnFailure, standingFailureCopy } from "./agentChat";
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
  switch_account: "account.action",
};

/** How one failed turn looks. */
export interface FailureLook {
  readonly failure: AgentChatTurnFailure;
  /** When the limit that stopped it resets. */
  readonly resets?: string;
  /** The conversation went on after it, so it asks nothing of anybody. */
  readonly past: boolean;
  /** Dure goes on by itself after it. */
  readonly goesOn?: GoesOn;
}

/** How the turn that `failed` looks. `stands`: the conversation did not go on
 * after it. `quiet`: it was sent again, or a message is on its way, so it
 * offers nothing. `closed`: the agent ended. `repairs`: what its computer's
 * listing says Dure does about it (`AgentChatViewOptions.repairs`). */
export function failureLook(failed: AgentChatTurnFailure, now: {
  readonly stands: boolean;
  readonly missingCause: boolean;
  readonly quiet: boolean;
  readonly canSwitch: boolean;
  readonly closed: boolean;
  readonly repairs: { readonly goesOn?: GoesOn } | undefined;
  readonly resets: string | undefined;
}): FailureLook {
  // An explicit wait can explain a failure outside the loaded page. A known
  // cause still takes precedence over a listing left over from an earlier turn.
  const repair = now.stands && (failed.passing || now.missingCause) ? now.repairs : undefined;
  const goesOn = repair?.goesOn ?? (repair && failed.passing ? { words: t(failed.passing) } : undefined);
  return {
    failure: {
      ...failed,
      recoveries: now.quiet || now.closed || !now.stands ? []
        : failed.recoveries.filter(({ kind }) => kind !== "switch_account" || now.canSwitch),
    },
    ...(now.resets !== undefined && { resets: now.resets }),
    past: !now.stands,
    ...(goesOn && { goesOn: now.quiet ? { words: goesOn.words } : goesOn }),
  };
}

/** The row of a failed turn: what Dure does about it, or the failure. */
export function failedTurnRow(
  look: FailureLook,
  presses: RequestPresses,
  recover: (recovery: AgentChatRecovery) => void,
  onRemove?: () => void,
  deliveryLine?: (line: HTMLElement) => HTMLElement,
): HTMLElement {
  return look.goesOn ? goesOnRow(look.goesOn, presses) : failureRow(look, recover, onRemove, deliveryLine);
}

/**
 * A failed turn the computer said why of, as the desktop draws it: Dure's
 * sentence first, the provider's own words quieter beneath it, and what the
 * phone can do about it.
 */
function failureRow(
  { failure, resets, past }: FailureLook,
  recover: (recovery: AgentChatRecovery) => void,
  onRemove?: () => void,
  deliveryLine?: (line: HTMLElement) => HTMLElement,
): HTMLElement {
  const look = past ? " agent-chat__failure--quiet" : failure.unconfirmed ? " agent-chat__failure--unconfirmed" : failure.atLimit ? " agent-chat__failure--limit" : "";
  const block = element("div", `agent-chat__failure${look}`);
  const sentence = element(failure.unconfirmed ? "span" : "p", "agent-chat__failure-sentence", t(past ? failure.copy : standingFailureCopy(failure)));
  block.append(failure.unconfirmed && deliveryLine ? deliveryLine(sentence) : sentence);
  // In place of the provider's words, as on the desktop: they may name another time.
  if (resets) {
    block.append(element("p", "agent-chat__failure-detail", resets));
  } else if (failure.detail) {
    const detail = detailText(failure.detail);
    block.append(withMessageLang(element("p", "agent-chat__failure-detail", detail), detail));
  }
  // The agent may be at work on a message that nobody confirmed.
  const remove = failure.unconfirmed ? undefined : onRemove;
  if (failure.recoveries.length > 0 || remove) {
    const actions = element("div", "agent-chat__failure-actions");
    for (const recovery of failure.recoveries) {
      const button = element("button", "chat__meta-action", t(RECOVERY_LABELS[recovery.kind]));
      button.type = "button";
      button.addEventListener("click", () => recover(recovery));
      actions.append(button);
    }
    if (remove) {
      const removeButton = element("button", "chat__meta-action chat__meta-action--destructive", t("agentRemove.action"));
      removeButton.type = "button";
      removeButton.addEventListener("click", () => remove());
      actions.append(removeButton);
    }
    block.append(actions);
  }
  return block;
}

/** A turn that a passing fault cut off, while Dure goes on by itself (#4529):
 * a quiet line in the failure's place, with the two choices once there is a
 * wait to choose about. */
function goesOnRow({ words, choice }: GoesOn, presses: RequestPresses): HTMLElement {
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
