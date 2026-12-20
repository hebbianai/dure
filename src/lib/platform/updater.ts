import type { Update } from "@tauri-apps/plugin-updater";
import { checkAppUpdateFeed, getsBetaVersions } from "@/lib/platform/appUpdateFeed";
import { AppUpdateSession } from "@/lib/platform/appUpdateSession";
import { createValueStore } from "@/lib/state/broadcast";
import { worktreeReleaseProfile } from "@/lib/platform/worktreeReleaseProfile";
import { openSettingsPage } from "@/lib/settings/settingsBus";
import { settleWithin } from "@/lib/scheduling/settleWithin";
import {
  clearMaintenanceLaneInterval,
  setMaintenanceLaneInterval,
} from "@/lib/scheduling/maintenanceLaneInterval";
import {
  clearUpdateNotice,
  performUpdateNoticeAction,
  updateNoticeSnapshot,
} from "@/lib/updates/updateNotice";
import { useStore } from "@/store";

export const APP_UPDATE_SOURCE_REF = "dure.app";
/** How long a person's action waits for the feed before acting on the release
 * it chose. A check timeout would also cap the download, which inherits it. */
const ACTION_CHECK_WAIT_MS = 15_000;

type AppUpdateCheckStatus = "idle" | "checking" | "current" | "available" | "error" | "unsupported";
const status = createValueStore<AppUpdateCheckStatus>("idle");
export const appUpdateCheckSnapshot = status.get;
export const subscribeAppUpdateChecks = status.subscribe;
/** The check under way, and the feed it reads: Beta or Stable. */
let inFlight: { beta: boolean; result: Promise<AppUpdateCheckStatus> } | undefined;
let session: AppUpdateSession | undefined;
/** The feed the session's release came from. */
let sessionBeta = true;

/** The session whose notice is projected; without a notice it owns no action. */
function offer(): AppUpdateSession | undefined {
  return session && updateNoticeSnapshot().notices.some((notice) => notice.sourceRef === APP_UPDATE_SOURCE_REF) ? session : undefined;
}

/** Manual, scheduled and action-time checks of one feed share one request
 * and result; a check of the other feed, after "Get Beta versions" changed,
 * runs once that one settled. Only the notice action owns installation;
 * stopping a schedule does not discard an active check. */
export function checkForAppUpdates(): Promise<AppUpdateCheckStatus> {
  if (worktreeReleaseProfile()) {
    status.set("unsupported");
    return Promise.resolve("unsupported");
  }
  const beta = getsBetaVersions(useStore.getState().uiPrefs);
  if (inFlight) {
    return inFlight.beta === beta ? inFlight.result : inFlight.result.then(() => checkForAppUpdates());
  }
  if (offer()?.replaceable === false) return Promise.resolve("available");
  // Register the request before notifying subscribers, including reentrant callers.
  const result = Promise.resolve().then(async (): Promise<AppUpdateCheckStatus> => {
    try {
      return await adopt(await checkAppUpdateFeed(beta), beta);
    } catch {
      return "error";
    }
  }).then((checked) => {
    inFlight = undefined;
    status.set(checked);
    return checked;
  });
  inFlight = { beta, result };
  status.set("checking");
  return result;
}

/** A person asked for a Dure update outside Settings: check now and open
 * Settings > General, where App updates reports every outcome. */
export function checkForAppUpdatesInSettings(): void {
  void checkForAppUpdates();
  openSettingsPage("general");
}

/** Make a check result the offer unless the current session keeps its
 * release. On one feed offers only move forward; after a switch to the other
 * feed, its result replaces any offer that hasn't started installing. */
async function adopt(update: Update | null, beta: boolean): Promise<AppUpdateCheckStatus> {
  const current = offer();
  if (current && (!current.replaceable || (sessionBeta === beta && !current.supersededBy(update)))) {
    await update?.close();
    return "available";
  }
  const previous = session;
  // Transfer the visible action synchronously before retiring native resources.
  // No click may start a download on the resource whose close() is pending.
  if (update) {
    const next: AppUpdateSession = new AppUpdateSession(APP_UPDATE_SOURCE_REF, update, () => act(next));
    session = next;
    sessionBeta = beta;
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
    await settleWithin(checkForAppUpdates(), ACTION_CHECK_WAIT_MS, undefined);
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
