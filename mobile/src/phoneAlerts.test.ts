// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { createPhoneAlerts } from "./phoneAlerts";
import { DEFAULT_SETTINGS_PREFERENCES } from "./settingsPreferences";

const tick = () => new Promise<void>((resolve) => setTimeout(resolve, 0));

function setVisibility(state: DocumentVisibilityState): void {
  Object.defineProperty(document, "visibilityState", {
    configurable: true,
    value: state,
  });
}

describe("createPhoneAlerts delivered-alert reconciliation", () => {
  afterEach(() => {
    setVisibility("visible");
  });

  it("reconciles on visible startup and on returning to the foreground, coalescing overlap", async () => {
    setVisibility("visible");
    let finishFirst: (() => void) | undefined;
    const reconcile = vi.fn(
      () =>
        new Promise<void>((resolve) => {
          if (!finishFirst) {
            finishFirst = resolve;
          } else {
            resolve();
          }
        }),
    );

    const alerts = createPhoneAlerts({
      settings: () => DEFAULT_SETTINGS_PREFERENCES,
      changed: () => undefined,
      asked: () => undefined,
      reconcile,
    });

    // Startup while visible starts one reconcile immediately.
    expect(reconcile).toHaveBeenCalledTimes(1);

    // Returning to foreground while the first is still running coalesces into one trailing run.
    setVisibility("hidden");
    document.dispatchEvent(new Event("visibilitychange"));
    setVisibility("visible");
    document.dispatchEvent(new Event("visibilitychange"));
    document.dispatchEvent(new Event("visibilitychange"));
    expect(reconcile).toHaveBeenCalledTimes(1);

    finishFirst?.();
    await tick();
    expect(reconcile).toHaveBeenCalledTimes(2);

    // Further foreground return runs again; hidden never reconciles.
    setVisibility("hidden");
    document.dispatchEvent(new Event("visibilitychange"));
    expect(reconcile).toHaveBeenCalledTimes(2);
    setVisibility("visible");
    document.dispatchEvent(new Event("visibilitychange"));
    expect(reconcile).toHaveBeenCalledTimes(3);

    alerts.dispose();
    document.dispatchEvent(new Event("visibilitychange"));
    expect(reconcile).toHaveBeenCalledTimes(3);
  });

  it("does not reconcile on startup when launched hidden", () => {
    setVisibility("hidden");
    const reconcile = vi.fn(async () => undefined);
    const alerts = createPhoneAlerts({
      settings: () => DEFAULT_SETTINGS_PREFERENCES,
      changed: () => undefined,
      asked: () => undefined,
      reconcile,
    });
    expect(reconcile).not.toHaveBeenCalled();
    alerts.dispose();
  });
});
