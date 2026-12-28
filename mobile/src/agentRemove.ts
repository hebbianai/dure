/**
 * Stopping and removing an agent from the phone (`RemoveAgentV1`).
 *
 * A reachable computer offers this for a removable session or a failed
 * start. Only the latter carries the time of the failure.
 * The confirmation comes first, then the owner check every approval passes
 * (`approvalAnswers.ts`). The workspace, files and history stay.
 */

import type { HubAgentRemoveRefusal } from "@/lib/hub/agentRemoveWire";
import type { WorkListChoices } from "@/lib/work/workSections";
import { type RowRoute, type SessionSource, sessionOrigin, type UnifiedRow } from "./allSessions";
import type { AgentRemoveOutcome } from "./agentRemoveWire";
import { sendAgentRemoval } from "./approvalAnswers";
import type { ApprovalGate } from "./approvalGate";
import iconTrash from "./assets/icon-trash.svg";
import { renderConfirmDialog } from "./confirmDialog";
import { t } from "./i18n";
import type { RowMenuItem } from "./sessionRowMenu";

export type RemovableAgent = {
  readonly hubId: string;
  readonly agentId: string;
  readonly title: string;
} & (
  | { readonly sessionId: string; readonly source: SessionSource; readonly startFailedAtMs?: never }
  | { readonly sessionId?: never; readonly source?: never; readonly startFailedAtMs: number; readonly hideOnRemove?: WorkListChoices["hidden"] }
);

export type RemoveConfirmState = RemovableAgent & { readonly busy?: boolean };

/**
 * The agent removal target for one session row, from the first reachable
 * computer that advertised `presentation.removable` for it.
 */
export function removableAgentOf(
  routes: readonly RowRoute[],
  row: Pick<UnifiedRow, "title" | "source">,
): RemovableAgent | undefined {
  for (const { hub, session } of routes) {
    if (!hub.reachable) continue;
    const { presentation } = session;
    const agentId = presentation?.agentId;
    if (presentation?.removable === true && agentId) {
      return { hubId: hub.hubId, agentId, sessionId: session.session_id, source: sessionOrigin(row.source), title: row.title };
    }
  }
  return undefined;
}

/** Row-menu item when this session's computer allows removing the agent. */
export function removeAgentMenuItem(
  routes: readonly RowRoute[],
  row: Pick<UnifiedRow, "title" | "source">,
  onSelect: (target: RemovableAgent) => void,
): RowMenuItem | undefined {
  const target = removableAgentOf(routes, row);
  if (!target) return undefined;
  return {
    id: "remove",
    label: t("agentRemove.action"),
    icon: iconTrash,
    destructive: true,
    separated: true,
    run: () => onSelect(target),
  };
}

/** Confirmation modal explaining that workspace files and history are kept. */
export function renderRemoveAgentConfirm(
  target: RemoveConfirmState,
  actions: { readonly cancel: () => void; readonly confirm: () => void },
): HTMLElement {
  return renderConfirmDialog(
    {
      title: t("agentRemove.confirm.title", { name: target.title }),
      // A start that failed has no agent to stop.
      description: t(target.startFailedAtMs === undefined ? "agentRemove.confirm.description" : "agentRemove.confirm.failedStart"),
      confirmLabel: t("agentRemove.confirm.verb"),
      busy: target.busy === true,
    },
    actions,
  );
}

/** Removes agents, one press at a time. */
export interface AgentRemover {
  /** After the confirmation: checks the owner, asks the computer, says how it
   * went and reads the lists again. */
  readonly remove: (target: RemovableAgent) => Promise<void>;
}

export function createAgentRemover(port: {
  readonly gate: () => ApprovalGate;
  readonly newActionId: () => string;
  readonly describeError: (error: unknown) => string;
  readonly report: (message: string) => void;
  /** The owner check or the computer's answer is in. */
  readonly finish: (removed: boolean) => void;
  readonly hideRemoved: (mark: WorkListChoices["hidden"]) => void;
  readonly refresh: (failedStartHub?: string) => Promise<void>;
  readonly onRefusal: (message: string) => void;
}): AgentRemover {
  /** The last press whose outcome is unknown, so pressing Remove on that agent
   * again is the same press and never a second removal. */
  let open: { readonly agent: string; readonly actionId: string } | undefined;

  return {
    async remove(target) {
      const { hubId, agentId, startFailedAtMs } = target;
      const agent = JSON.stringify([hubId, agentId, startFailedAtMs]);
      // A late confirmation for a failed start must never stop a live session.
      const prefix = startFailedAtMs === undefined ? "" : `start:${startFailedAtMs}:`;
      const actionId = open?.agent === agent ? open.actionId : prefix + port.newActionId();
      open = { agent, actionId };
      let answer: AgentRemoveOutcome | undefined;
      let refusal: string | undefined;
      try {
        answer = await sendAgentRemoval(port.gate(), hubId, agentId, actionId);
        // The owner check did not pass, which its own notice says. Nothing was sent.
        if (answer === undefined) {
          open = undefined;
          return port.finish(false);
        }
        if (answer.code !== "screen_silent") open = undefined;
        if (answer.removed) {
          if (target.startFailedAtMs !== undefined && target.hideOnRemove) port.hideRemoved(target.hideOnRemove);
          port.report(t("agentRemove.done"));
        } else refusal = (startFailedAtMs !== undefined && failedStartRefusal(answer.code)) || agentRemoveRefusalText(answer.code);
      } catch (error) {
        refusal = port.describeError(error);
      }
      port.finish(answer?.removed === true);
      try {
        await port.refresh(startFailedAtMs === undefined ? undefined : hubId);
      } finally {
        // A read clears the banner, so the refusal is shown after it.
        if (refusal !== undefined) port.onRefusal(refusal);
      }
    },
  };
}

const REFUSALS: { readonly [Code in HubAgentRemoveRefusal]: string } = {
  invalid_request: "agentRemove.refused.unknown",
  agent_unknown: "agentRemove.refused.agentUnknown",
  not_removable: "agentRemove.refused.notRemovable",
  screen_unreachable: "hub.refused.screenUnreachable",
  screen_silent: "agentRemove.refused.screenSilent",
  source_retained: "agentRemove.refused.sourceRetained",
  remove_failed: "agentRemove.refused.failed",
  unknown: "agentRemove.refused.unknown",
};

/** What a failed start's own refusals say: its agent may be running, since a
 * later try or a launch left it a session, or it failed anew since the person
 * looked. */
function failedStartRefusal(code: HubAgentRemoveRefusal | null): string | undefined {
  if (code === "source_retained") return t("agentRemove.refused.started");
  if (code === "not_removable") return t("agentRemove.refused.startChanged");
  return undefined;
}

/** Why the computer did not remove the agent, in this phone's words. */
export function agentRemoveRefusalText(code: HubAgentRemoveRefusal | null): string {
  return t(REFUSALS[code ?? "unknown"]);
}
