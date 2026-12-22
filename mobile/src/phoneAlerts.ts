import { onAndroid } from "./devicePlatform";
import { ipc } from "./ipc";
import { notificationPermission } from "./notificationDelivery";
import type { NotificationPermission } from "./notificationPolicy";
import { createPushSync, type PushSyncState } from "./pushNotifications";
import {
  resolveSettingsLanguage,
  saveSettingsPreferences,
  type SettingsPreferences,
} from "./settingsPreferences";

/**
 * Keeps the paired computers told which alerts this phone takes: on request,
 * and each time the app comes to the front.
 */
export function createPhoneAlerts(options: {
  settings(): SettingsPreferences;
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

  const syncInFront = () => {
    if (document.visibilityState === "visible") sync();
  };
  document.addEventListener("visibilitychange", syncInFront);

  return {
    sync,
    askOnce,
    dispose() {
      disposed = true;
      push.dispose();
      document.removeEventListener("visibilitychange", syncInFront);
    },
  };
}
