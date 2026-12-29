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
 * What an item says and sends, and how a row shows the value, is a table
 * keyed by kind, so the next setting is one more entry here and the menu
 * does not change.
 */

import {
  HUB_AGENT_SETTING_KINDS,
  type HubAgentSetting,
  type HubAgentSettingKind,
  type HubAgentSettingRefusal,
} from "@/lib/hub/agentSettingWire";
import type { SessionPresentation } from "@/lib/hub/sessionPresentation";
import type { HubSessions, RowRoute } from "./allSessions";
import iconArrowUpRight from "./assets/icon-arrow-up-right.svg";
import iconBell from "./assets/icon-bell.svg";
import iconBellOff from "./assets/icon-bell-off.svg";
import iconGitPullRequest from "./assets/icon-git-pull-request.svg";
import iconLock from "./assets/icon-lock.svg";
import { t } from "./i18n";
import type { RowMenuItem } from "./sessionRowMenu";

/** What the menu changes: a setting of one of its kinds. */
type MenuSetting = Extract<HubAgentSetting, { kind: HubAgentSettingKind }>;

/** One menu item: what it says, and the change it asks the computer for. */
export interface AgentSettingAction {
  readonly id: string;
  readonly hubId: string;
  readonly agentId: string;
  /** Already through `t()`. */
  readonly label: string;
  /** An imported SVG, for the row menu's `glyph`. */
  readonly icon: string;
  /** A switch's state, for a kind the menu draws as one (checked when on);
   * absent for a kind whose item names the change instead. */
  readonly checked?: boolean;
  readonly setting: MenuSetting;
  /** The report once the computer applied it. Already through `t()`. */
  readonly done: string;
}

type ActionCopy = Omit<AgentSettingAction, "id" | "hubId" | "agentId">;

interface KindRule<Kind extends HubAgentSettingKind> {
  /** The item a row offers, as the desktop's menu does: the change to the
   * opposite of its state, or a switch showing it. */
  readonly offer: (presentation: SessionPresentation) => ActionCopy;
  /** Whether the row already shows this value. */
  readonly shows: (presentation: SessionPresentation, setting: Extract<HubAgentSetting, { kind: Kind }>) => boolean;
}

const KINDS: { readonly [Kind in HubAgentSettingKind]: KindRule<Kind> } = {
  // The desktop account menu's switch: at a usage limit, recovery waits for
  // the reset instead of moving the agent to another account.
  recovery_pinned: {
    offer: (presentation) => {
      const pinned = presentation.recoveryPinned === true;
      return {
        label: t("agentSetting.recoveryPin.keep"),
        icon: iconLock,
        checked: pinned,
        setting: { kind: "recovery_pinned", pinned: !pinned },
        done: t(pinned ? "agentSetting.recoveryPin.released" : "agentSetting.recoveryPin.kept"),
      };
    },
    shows: (presentation, { pinned }) => (presentation.recoveryPinned === true) === pinned,
  },
  // The desktop agent menu's switch (#3272): Dure tells the agent when a check
  // fails or a review arrives on its open pull request.
  follow_pull_request: {
    offer: (presentation) => {
      const following = presentation.followPullRequest === true;
      return {
        label: t("agentSetting.followPr.label"),
        icon: iconGitPullRequest,
        checked: following,
        setting: { kind: "follow_pull_request", following: !following },
        done: t(following ? "agentSetting.followPr.off" : "agentSetting.followPr.on"),
      };
    },
    shows: (presentation, { following }) => (presentation.followPullRequest === true) === following,
  },
  notifications_muted: {
    offer: (presentation) =>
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
    shows: (presentation, { muted }) => (presentation.notificationsMuted === true) === muted,
  },
};

/**
 * The setting items for one session row: for each kind in menu order, from the
 * first reachable computer whose row names the agent and offers that kind.
 */
export function agentSettingActions(
  routes: readonly RowRoute[],
): AgentSettingAction[] {
  const actions: AgentSettingAction[] = [];
  for (const kind of HUB_AGENT_SETTING_KINDS) {
    for (const { hub, session } of routes) {
      if (!hub.reachable) continue;
      const { presentation } = session;
      const agentId = presentation?.agentId;
      if (!presentation || !agentId) continue;
      if (!(presentation.agentSettings ?? []).includes(kind)) continue;
      actions.push({
        id: `setting-${kind}`,
        hubId: hub.hubId,
        agentId,
        ...KINDS[kind].offer(presentation),
      });
      break;
    }
  }
  return actions;
}

function pullRequestItem(routes: readonly RowRoute[], open: (url: string) => void): RowMenuItem | undefined {
  for (const { hub, session } of routes) {
    const pr = session.presentation?.pullRequest;
    if (!hub.reachable || !session.presentation?.agentId || !pr) continue;
    const { number, url, state, checksFailed } = pr;
    if (!Number.isSafeInteger(number) || number < 1 || typeof url !== "string" || !url.startsWith("https://")) continue;
    try {
      new URL(url);
    } catch {
      continue;
    }
    let key = "agentSetting.pr.open";
    if (state === "merged") key = "agentSetting.pr.merged";
    if (state === "closed") key = "agentSetting.pr.closed";
    if (state === "open" && checksFailed === true) key = "agentSetting.pr.failed";
    return { id: "pull-request", label: t(key, { number }), icon: iconArrowUpRight, run: () => open(url) };
  }
}

/** The link occupies the follow switch's place even when that switch is absent. */
export function agentSettingMenuItems(
  routes: readonly RowRoute[],
  menu: {
    close: () => void;
    change: (action: AgentSettingAction) => void;
    open: (url: string) => void;
  },
): RowMenuItem[] {
  const actions = agentSettingActions(routes);
  const items: RowMenuItem[] = [];
  for (const kind of HUB_AGENT_SETTING_KINDS) {
    if (kind === "follow_pull_request") {
      const link = pullRequestItem(routes, (url) => { menu.close(); menu.open(url); });
      if (link) items.push(link);
    }
    const action = actions.find((item) => item.setting.kind === kind);
    if (action) items.push(agentSettingMenuItem(action, () => { menu.close(); menu.change(action); }));
  }
  return items;
}

/** The row menu's item for an action: its words, glyph and, for a switch,
 * its state. `run` is what a press does. */
export function agentSettingMenuItem(action: AgentSettingAction, run: () => void): RowMenuItem {
  return {
    id: action.id,
    label: action.label,
    icon: action.icon,
    ...(action.checked === undefined ? {} : { checked: action.checked }),
    run,
  };
}

/**
 * Whether the catalog already shows a change the computer applied.
 *
 * The computer answers as soon as it changes the agent and republishes its
 * catalog a moment later, so the read right after the answer can still
 * carry the old value. A row that is gone shows nothing left to wait for.
 */
export function agentSettingShown(hubs: readonly HubSessions[], action: AgentSettingAction): boolean {
  const presentation = hubs
    .find((hub) => hub.hubId === action.hubId)
    ?.sessions.find((session) => session.presentation?.agentId === action.agentId)?.presentation;
  // Each kind's rule reads its own setting; TypeScript cannot follow that
  // pairing through an index, so it is widened once here.
  const rule = KINDS[action.setting.kind] as KindRule<HubAgentSettingKind>;
  return !presentation || rule.shows(presentation, action.setting);
}

const REFUSALS: { readonly [Code in HubAgentSettingRefusal]: string } = {
  invalid_request: "agentSetting.refused.unknown",
  agent_unknown: "agentSetting.refused.agentUnknown",
  screen_unreachable: "hub.refused.screenUnreachable",
  screen_silent: "agentSetting.refused.screenSilent",
  apply_failed: "agentSetting.refused.applyFailed",
  no_branch: "agentSetting.refused.noBranch",
  unknown: "agentSetting.refused.unknown",
};

/** Why the computer did not apply a setting, in this phone's words. */
export function agentSettingRefusalText(code: HubAgentSettingRefusal | null): string {
  return t(REFUSALS[code ?? "unknown"]);
}

/** Apply one agent setting and refresh the catalog until the new value appears. */
export async function executeAgentSetting(
  action: AgentSettingAction,
  callbacks: {
    readonly apply: (hubId: string, agentId: string, setting: HubAgentSetting) => Promise<{ applied: boolean; code: HubAgentSettingRefusal | null }>;
    readonly describeError: (error: unknown) => string;
    readonly report: (message: string) => void;
    readonly refresh: () => Promise<void>;
    readonly hubs: () => readonly HubSessions[];
    readonly onRefusal: (message: string) => void;
  },
): Promise<void> {
  let applied = false;
  let refusal: string | undefined;
  try {
    const answer = await callbacks.apply(action.hubId, action.agentId, action.setting);
    applied = answer.applied;
    if (applied) callbacks.report(action.done);
    else refusal = agentSettingRefusalText(answer.code);
  } catch (error) {
    refusal = callbacks.describeError(error);
  }
  try {
    await callbacks.refresh();
    if (applied && !agentSettingShown(callbacks.hubs(), action)) await callbacks.refresh();
  } finally {
    if (refusal !== undefined) callbacks.onRefusal(refusal);
  }
}
