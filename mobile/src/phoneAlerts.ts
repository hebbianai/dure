import { onAndroid } from "./devicePlatform";
import { ipc } from "./ipc";
import type { LastConversation } from "./lastConversation";
import type { PersonalTalk } from "./personalCommands";
import { placeOf } from "./personalPlaces";
import type { PushView } from "./pushCommands";
import { notificationPermission } from "./notificationDelivery";
import type { NotificationPermission } from "./notificationPolicy";
import { createPushSync, type PushSyncState } from "./pushNotifications";
import {
  resolveSettingsLanguage,
  saveSettingsPreferences,
  type SettingsPreferences,
} from "./settingsPreferences";

/** A tap names the catalog key (the Chat-owned agent ID or the current
 * Hmux session ID), never a terminal's separate presentation.agentId. */
export function visiblePushView(
  hubs: readonly { id: string }[],
  open: PersonalTalk | LastConversation | undefined,
): PushView | null {
  if (!open || "talk" in open) return null;
  const view = "row" in open
    ? { hub: placeOf(open.source.id).hubId, conversation: open.row.conversation }
    : { hub: open.hubId, session: open.sessionId };
  return hubs.some(({ id }) => id === view.hub) ? view : null;
}

/**
 * Keeps the paired computers told which alerts this phone takes: on request,
 * and each time the app comes to the front.
 */
export function createPhoneAlerts(options: {
  settings(): SettingsPreferences;
  view(): PushView | null;
  changed(state: PushSyncState): void;
  /** The system's sheet was answered; `settings` are already saved. */
  asked(settings: SettingsPreferences, permission: NotificationPermission): void;
}) {
  const push = createPushSync({
    permission: () => notificationPermission(false),
    synchronize: ipc.syncPushNotifications,
    changed: options.changed,
  });
  let asked = false;
  let disposed = false;

  function sync(): void {
    const { notifications, language } = options.settings();
    push.request({ preference: notifications, language: resolveSettingsLanguage(language) });
  }

  /**
   * Shows the system's notification sheet once by itself, on a phone with a
   * paired computer that was never asked: until the system allows alerts,
   * every sync tells the computers to send none (#3462). iPhones only: no
   * other phone takes alerts from a computer, and Android reads a refusal as
   * not asked.
   */
  async function askOnce(): Promise<void> {
    if (asked || options.settings().notifications === "off" || onAndroid(navigator.userAgent)) return;
    asked = true;
    if ((await notificationPermission(false)) !== "prompt" || disposed) return;
    const permission = await notificationPermission(true);
    if (disposed) return;
    // Picking a choice asks the system, so nobody picked the "approvals" of a
    // phone that was never asked: it is the default from before "all".
    const current = options.settings();
    const settings: SettingsPreferences = current.notifications === "approvals"
      ? { ...current, notifications: "all" }
      : current;
    saveSettingsPreferences(settings);
    options.asked(settings, permission);
    sync();
  }

  // The native page-load hook starts empty, including after a reload.
  let last = JSON.stringify(null);
  let hidden = false;
  function reportView(): void {
    if (onAndroid(navigator.userAgent)) return;
    const view = disposed || hidden ? null : options.view();
    const key = JSON.stringify(view);
    if (key === last) return;
    last = key;
    void ipc.pushView(view).catch(() => {});
  }
  const hide = () => { hidden = true; reportView(); };
  const show = () => { hidden = false; reportView(); };
  window.addEventListener("pagehide", hide);
  window.addEventListener("pageshow", show);
  const syncInFront = () => {
    reportView();
    if (document.visibilityState === "visible") sync();
  };
  document.addEventListener("visibilitychange", syncInFront);

  return {
    sync,
    reportView,
    askOnce,
    dispose() {
      disposed = true;
      reportView();
      window.removeEventListener("pagehide", hide);
      window.removeEventListener("pageshow", show);
      push.dispose();
      document.removeEventListener("visibilitychange", syncInFront);
    },
  };
}
