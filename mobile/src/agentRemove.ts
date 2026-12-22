/**
 * Stopping and removing an agent from the phone (`RemoveAgentV1`).
 *
 * Offered only for rows where a reachable computer advertised
 * `presentation.removable === true`, so older computers are never asked.
 * Workspaces, worktrees and conversation history are always preserved.
 */

import type { HubAgentRemoveRefusal } from "@/lib/hub/agentRemoveWire";
import type { HubSessions } from "./allSessions";
import iconTrash from "./assets/icon-trash.svg";
import { renderConfirmDialog } from "./confirmDialog";
import { t } from "./i18n";
import { invoke } from "./invokeCommand";
import type { RowMenuItem } from "./sessionRowMenu";

export interface AgentRemoveOutcome {
  removed: boolean;
  detail: string | null;
  code: HubAgentRemoveRefusal | null;
}

export interface RemovableAgent {
  readonly hubId: string;
  readonly agentId: string;
  readonly sessionId: string;
  readonly title: string;
}

export type RemoveConfirmState = RemovableAgent & { readonly busy?: boolean };

/** Ask the paired computer to stop and remove one agent while preserving files and history. */
function hubRemoveAgent(
  hubId: string,
  agentId: string,
  actionId: string,
): Promise<AgentRemoveOutcome> {
  return invoke<AgentRemoveOutcome>("hub_remove_agent", {
    id: hubId,
    input: { agentId, actionId },
  });
}

/**
 * The agent removal target for one session row, from the first reachable
 * computer that advertised `presentation.removable` for it.
 */
export function removableAgentOf(
  hubs: readonly HubSessions[],
  sessionId: string,
  title: string,
): RemovableAgent | undefined {
  for (const hub of hubs) {
    if (!hub.reachable) continue;
    const presentation = hub.sessions.find((session) => session.session_id === sessionId)?.presentation;
    const agentId = presentation?.agentId;
    if (presentation?.removable === true && agentId) {
      return { hubId: hub.hubId, agentId, sessionId, title };
    }
  }
  return undefined;
}

/** Row-menu item when this session's computer allows removing the agent. */
export function removeAgentMenuItem(
  hubs: readonly HubSessions[],
  sessionId: string,
  title: string,
  onSelect: (target: RemovableAgent) => void,
): RowMenuItem | undefined {
  const target = removableAgentOf(hubs, sessionId, title);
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
      description: t("agentRemove.confirm.description"),
      confirmLabel: t("agentRemove.confirm.verb"),
      busy: target.busy === true,
    },
    actions,
  );
}

/** Run the removal RPC, toast/banner handling, and fresh catalog read. */
export async function executeAgentRemove(
  target: RemovableAgent,
  actionId: string,
  callbacks: {
    readonly describeError: (error: unknown) => string;
    readonly report: (message: string) => void;
    readonly finish: (removed: boolean) => void;
    readonly refresh: () => Promise<void>;
    readonly onRefusal: (message: string) => void;
  },
): Promise<void> {
  let removed = false;
  let refusal: string | undefined;
  try {
    const answer = await hubRemoveAgent(target.hubId, target.agentId, actionId);
    removed = answer.removed;
    if (removed) callbacks.report(t("agentRemove.done"));
    else refusal = agentRemoveRefusalText(answer.code);
  } catch (error) {
    refusal = callbacks.describeError(error);
  }
  callbacks.finish(removed);
  try {
    await callbacks.refresh();
  } finally {
    if (refusal !== undefined) callbacks.onRefusal(refusal);
  }
}

const REFUSALS: { readonly [Code in HubAgentRemoveRefusal]: string } = {
  invalid_request: "agentRemove.refused.unknown",
  agent_unknown: "agentRemove.refused.agentUnknown",
  screen_unreachable: "hub.refused.screenUnreachable",
  screen_silent: "agentRemove.refused.screenSilent",
  source_retained: "agentRemove.refused.sourceRetained",
  remove_failed: "agentRemove.refused.failed",
  unknown: "agentRemove.refused.unknown",
};

/** Why the computer did not remove the agent, in this phone's words. */
export function agentRemoveRefusalText(code: HubAgentRemoveRefusal | null): string {
  return t(REFUSALS[code ?? "unknown"]);
}
