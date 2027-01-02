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
import { currentRowKey, type ListingInput, type RowRoute, type SessionSource, sessionOrigin, type UnifiedRow, type UnifiedSource } from "./allSessions";
import type { AgentRemoveOutcome } from "./agentRemoveWire";
import { sendAgentRemoval } from "./approvalAnswers";
import type { ApprovalGate } from "./approvalGate";
import iconTrash from "./assets/icon-trash.svg";
import { renderConfirmDialog } from "./confirmDialog";
import { t } from "./i18n";
import { ipc } from "./ipc";
import { agentDraft, type ReplyKey } from "./personalKept";
import { agentPlace } from "./personalPlaces";
import { createRequestPresses, type RequestPresses } from "./requestPress";
import type { RowMenuItem } from "./sessionRowMenu";

export type RemovableAgent = {
  readonly hubId: string;
  readonly agentId: string;
  readonly title: string;
} & (
  | { readonly sessionId: string; readonly source: SessionSource; readonly chat?: { boxId: string; place: string }; readonly startFailedAtMs?: never }
  | { readonly sessionId?: never; readonly source?: never; readonly chat?: never; readonly startFailedAtMs: number; readonly hideOnRemove?: WorkListChoices["hidden"] }
);

interface Unsent {
  readonly draft: boolean;
  /** null when the computer couldn't tell us. */
  readonly queued: number | null;
}

export type RemoveConfirmState = RemovableAgent & {
  readonly busy?: boolean;
  readonly checking?: "reading" | "slow";
  readonly presses?: RequestPresses;
  /** During a recheck, keep showing the warning that was confirmed. */
  readonly unsent?: Unsent | null;
  readonly openChat?: () => void;
  readonly recheck?: () => Promise<boolean>;
};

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
      return {
        hubId: hub.hubId, agentId, sessionId: session.session_id, source: sessionOrigin(row.source), title: row.title,
        ...(session.agent_chat && { chat: { boxId: session.box_id, place: agentPlace(row.source) } }),
      };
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

/** Whether Remove should close the session beside the list. */
export function removingOpenAgent(
  listing: ListingInput, target: RemovableAgent | undefined, screen: { source: SessionSource; session: { session_id: string } },
): boolean {
  return !!target?.source && currentRowKey(listing, screen.source, screen.session.session_id) ===
    currentRowKey(listing, target.source, target.sessionId);
}

function moreToLose(before: Unsent | null, after: Unsent): boolean {
  if (after.draft && !before?.draft) return true;
  if (before?.queued === null) return false; // Already warned about any unsent messages.
  return after.queued === null || after.queued > (before?.queued ?? 0);
}

export function createRemovalPrompt(port: {
  current(): RemoveConfirmState | undefined;
  show(target: RemoveConfirmState): void;
  hasDraft(key?: ReplyKey): boolean;
  rows(): readonly UnifiedRow[];
  open(source: UnifiedSource): void;
}) {
  return async (target: RemovableAgent, rowKey?: string) => {
    if (!target.chat) return port.show(target);
    const { hubId, chat, sessionId } = target;
    // This phone's draft belongs to the account, whichever computer we asked.
    const key = { hubId: chat.place, agentId: sessionId };
    const openChat = () => {
      // Never discard a different Chat's open draft in order to copy this one.
      if (!rowKey || (port.hasDraft() && !port.hasDraft(key))) return;
      const source = port.rows().find((row) => row.key === rowKey)?.source;
      if (source?.kind === "hub" && source.session.agent_chat) port.open(source);
    };
    // Another device can queue a message while the prompt is open.
    const check = async (confirmed?: Unsent | null): Promise<boolean> => {
      let reading: RemoveConfirmState = { ...target, checking: "reading", unsent: confirmed, openChat };
      port.show(reading);
      const slow = setTimeout(() => {
        if (confirmed || port.current() !== reading) return;
        reading = { ...reading, checking: "slow" };
        port.show(reading);
      }, 1000);
      let queued: number | null = null;
      try {
        // Read the smallest page without marking Chat seen. Every page has the queue.
        const result = await ipc.hubAgentChatTimeline(hubId, { boxId: chat.boxId, agentId: sessionId }, undefined, 1);
        if (result.outcome === "timeline") queued = result.timeline?.queued?.length ?? null;
      } catch {
        // A computer that didn't answer may still have unsent messages.
      } finally {
        clearTimeout(slow);
      }
      if (port.current() !== reading) return false;
      const saved = agentDraft(key).read();
      const draft = port.hasDraft(key) || !!saved?.text.trim() || !!saved?.replies?.length;
      if (confirmed !== undefined && !moreToLose(confirmed, { queued, draft })) return true;
      const unsent = draft || queued !== 0 ? { queued, draft } : null;
      const presses = unsent ? createRequestPresses() : undefined;
      port.show({ ...target, unsent, openChat, presses, recheck: () => check(unsent) });
      return false;
    };
    await check();
  };
}

function unsentWarning({ queued, draft }: Unsent): string {
  // The hub truncates previews at MAX_AGENT_CHAT_QUEUED.
  const messages = queued === null ? t("agentRemove.confirm.unknown")
    : queued === 1 ? t("agentRemove.confirm.one")
    : t("agentRemove.confirm.many", { n: queued === 32 ? "32+" : queued });
  const items = queued === 0 ? t("agentRemove.confirm.draft")
    : draft ? t("agentRemove.confirm.both", { messages }) : messages;
  return t("agentRemove.confirm.unsent", { items });
}

/** Confirmation modal explaining that workspace files and history are kept. */
export function renderRemoveAgentConfirm(
  target: RemoveConfirmState,
  actions: { readonly cancel: () => void; readonly confirm: () => void },
): HTMLElement {
  return renderConfirmDialog(
    {
      title: t("agentRemove.confirm.title", { name: target.title }),
      checking: !!target.checking,
      presses: target.presses,
      lead: target.unsent ? unsentWarning(target.unsent) : target.checking === "slow" ? t("agentRemove.confirm.checking") : undefined,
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
