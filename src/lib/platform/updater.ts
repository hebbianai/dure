import { check, type Update } from "@tauri-apps/plugin-updater";
import { AppUpdateSession } from "@/lib/platform/appUpdateSession";
import { createValueStore } from "@/lib/state/broadcast";
import { worktreeReleaseProfile } from "@/lib/platform/worktreeReleaseProfile";
import { openSettingsPage } from "@/lib/settings/settingsBus";
import {
  clearMaintenanceLaneInterval,
  setMaintenanceLaneInterval,
} from "@/lib/scheduling/maintenanceLaneInterval";
import {
  clearUpdateNotice,
  performUpdateNoticeAction,
  updateNoticeSnapshot,
} from "@/lib/updates/updateNotice";

export const APP_UPDATE_SOURCE_REF = "dure.app";
/** How long a person's action waits for the feed before acting on the release
 * it chose. A check timeout would also cap the download, which inherits it. */
const ACTION_CHECK_WAIT_MS = 15_000;

type AppUpdateCheckStatus = "idle" | "checking" | "current" | "available" | "error" | "unsupported";
const status = createValueStore<AppUpdateCheckStatus>("idle");
export const appUpdateCheckSnapshot = status.get;
export const subscribeAppUpdateChecks = status.subscribe;
let inFlight: Promise<AppUpdateCheckStatus> | undefined;
let session: AppUpdateSession | undefined;

/** The session whose notice is projected; without a notice it owns no action. */
function offer(): AppUpdateSession | undefined {
  return session && updateNoticeSnapshot().notices.some((notice) => notice.sourceRef === APP_UPDATE_SOURCE_REF) ? session : undefined;
}

/** Manual, scheduled and action-time checks share one request and result.
 * Only the notice action owns installation; stopping a schedule does not
 * discard an active check. */
export function checkForAppUpdates(): Promise<AppUpdateCheckStatus> {
  if (worktreeReleaseProfile()) {
    status.set("unsupported");
    return Promise.resolve("unsupported");
  }
  if (inFlight) return inFlight;
  if (offer()?.replaceable === false) return Promise.resolve("available");
  // Register the request before notifying subscribers, including reentrant callers.
  inFlight = Promise.resolve().then(async (): Promise<AppUpdateCheckStatus> => {
    try {
      return await adopt(await check());
    } catch {
      return "error";
    }
  }).then((result) => {
    inFlight = undefined;
    status.set(result);
    return result;
  });
  status.set("checking");
  return inFlight;
}

/** A person asked for a Dure update outside Settings: check now and open
 * Settings > General, where App updates reports every outcome. */
export function checkForAppUpdatesInSettings(): void {
  void checkForAppUpdates();
  openSettingsPage("general");
}

/** Make a check result the offer unless the current session keeps its release. */
async function adopt(update: Update | null): Promise<AppUpdateCheckStatus> {
  const current = offer();
  if (current && !current.supersededBy(update)) {
    await update?.close();
    return "available";
  }
  const previous = session;
  // Transfer the visible action synchronously before retiring native resources.
  // No click may start a download on the resource whose close() is pending.
  if (update) {
    const next: AppUpdateSession = new AppUpdateSession(APP_UPDATE_SOURCE_REF, update, () => act(next));
    session = next;
    next.publish();
  } else {
    session = undefined;
    clearUpdateNotice(APP_UPDATE_SOURCE_REF);
  }
  previous?.close().catch((error: unknown) => console.warn("[updater] failed to release superseded resource", error));
  return update ? "available" : "current";
}

/** The notice action. It checks the feed first, so a person always installs
 * the newest published release rather than the one the notice first offered. */
async function act(chosen: AppUpdateSession): Promise<void> {
  if (chosen.replaceable) {
    let wait: ReturnType<typeof setTimeout> | undefined;
    await Promise.race([checkForAppUpdates(), new Promise((resolve) => { wait = setTimeout(resolve, ACTION_CHECK_WAIT_MS); })]);
    clearTimeout(wait);
  }
  // A newer release took over the notice: hand the person's action to it.
  if (session !== chosen) return performUpdateNoticeAction(APP_UPDATE_SOURCE_REF);
  status.set("available");
  await chosen.advance();
}

/** Check once after startup and hourly thereafter using the shared authority. */
export function startUpdateChecks(): () => void {
  if (worktreeReleaseProfile()) return () => {};
  let disposed = false;
  const checkOnce = () => {
    if (!disposed) void checkForAppUpdates();
  };
  const initial = setTimeout(() => void checkOnce(), 30_000);
  const interval = setMaintenanceLaneInterval(
    () => void checkOnce(),
    60 * 60 * 1000,
    "app-update-check",
  );
  return () => {
    disposed = true;
    clearTimeout(initial);
    clearMaintenanceLaneInterval(interval);
  };
}
