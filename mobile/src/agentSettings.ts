/**
 * The agent settings a session row's long-press menu changes on the computer
 * that owns the agent, such as muting its notifications (#729).
 *
 * # Only where the computer offers it
 *
 * A computer lists the kinds it applies on each agent row
 * (`presentation.agentSettings`), and only those become items. An older
 * computer lists none and is never asked; a newer one may list a kind this
 * phone does not know, which is skipped.
 *
 * # One entry per kind
 *
 * What an item says and sends is a table keyed by kind, so the next setting
 * is one more entry here and the menu does not change.
 */

import {
  HUB_AGENT_SETTING_KINDS,
  type HubAgentSetting,
  type HubAgentSettingKind,
} from "@/lib/hub/agentSettingWire";
import type { SessionPresentation } from "@/lib/hub/sessionPresentation";
import type { HubSessions } from "./allSessions";
import iconBell from "./assets/icon-bell.svg";
import iconBellOff from "./assets/icon-bell-off.svg";
import { t } from "./i18n";

/** One menu item: what it says, and the change it asks the computer for. */
export interface AgentSettingAction {
  readonly id: string;
  readonly hubId: string;
  readonly agentId: string;
  /** Already through `t()`. */
  readonly label: string;
  /** An imported SVG, for the row menu's `glyph`. */
  readonly icon: string;
  readonly setting: HubAgentSetting;
  /** The report once the computer applied it. Already through `t()`. */
  readonly done: string;
}

type ActionCopy = Omit<AgentSettingAction, "id" | "hubId" | "agentId">;

const ACTIONS: { readonly [Kind in HubAgentSettingKind]: (presentation: SessionPresentation) => ActionCopy } = {
  // The item offers the opposite of the row's state, as the desktop's does.
  notifications_muted: (presentation) =>
    presentation.notificationsMuted === true
      ? {
          label: t("agentSetting.notifications.unmute"),
          icon: iconBell,
          setting: { kind: "notifications_muted", muted: false },
          done: t("agentSetting.notifications.unmuted"),
        }
      : {
          label: t("agentSetting.notifications.mute"),
          icon: iconBellOff,
          setting: { kind: "notifications_muted", muted: true },
          done: t("agentSetting.notifications.muted"),
        },
};

/**
 * The setting items for one session row: from the first reachable computer
 * whose row names the agent, one per kind it offers and this phone knows.
 */
export function agentSettingActions(
  hubs: readonly HubSessions[],
  sessionId: string,
): AgentSettingAction[] {
  for (const hub of hubs) {
    if (!hub.reachable) continue;
    const presentation = hub.sessions.find((session) => session.session_id === sessionId)?.presentation;
    const agentId = presentation?.agentId;
    if (!presentation || !agentId) continue;
    const offered = presentation.agentSettings ?? [];
    return HUB_AGENT_SETTING_KINDS.filter((kind) => offered.includes(kind)).map((kind) => ({
      id: `setting-${kind}`,
      hubId: hub.hubId,
      agentId,
      ...ACTIONS[kind](presentation),
    }));
  }
  return [];
}

const REFUSALS: Readonly<Record<string, string>> = {
  agent_unknown: "agentSetting.refused.agentUnknown",
  screen_unreachable: "agentSetting.refused.screenUnreachable",
  screen_silent: "agentSetting.refused.screenSilent",
};

/** Why the computer did not apply a setting, in this phone's words. */
export function agentSettingRefusalText(code: string | null): string {
  const key = code ? REFUSALS[code] : undefined;
  return t(key ?? "agentSetting.refused.unknown");
}
