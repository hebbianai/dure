import { validAccountLimit } from "./launch-account.mjs";

// The launch candidate's recent() in sqlite/src/provider_recovery_usage.rs.
export const USAGE_OBSERVATION_FRESH_FOR_SECONDS = 30 * 60;

/** Agy names the model's first family word in exactly one quota group.
 * Shared with Rust through testdata/provider-quota-group-v1.json. */
export function quotaGroupForModel(model, groups) {
  const word = typeof model === "string" && model.match(/[a-zA-Z]+/u)?.[0].toLowerCase();
  if (!word || word.length < 2) return null;
  const named = groups.filter((group) => group.toLowerCase().split(/[^a-z0-9]+/u).includes(word));
  return named.length === 1 ? named[0] : null;
}

const list = (value) => Array.isArray(value) ? value : [];

/** As in ProviderLoginObservationV1::used_up_group, a group runs again
 * only after every full window resets. */
export function fullGroupWindow(usage, model, nowMs) {
  const windows = list(usage?.groupWindows);
  const groups = new Set([...list(usage?.quotaGroups), ...windows.map((w) => w?.group)]);
  const group = quotaGroupForModel(model, [...groups].filter((name) => typeof name === "string"));
  if (!group) return null;
  let last = null;
  for (const window of windows) {
    if (window?.group !== group || !Number.isFinite(window.usedPercent) || window.usedPercent < 100) continue;
    if (!Number.isSafeInteger(window.resetsAtMs)) return null;
    if (window.resetsAtMs > (last?.resetsAtMs ?? nowMs)) last = window;
  }
  return last;
}

/** The latest applicable reset, as in ProviderLoginObservationV1::launch_limit.
 * A newer status line can cover only the general windows. Check each window's
 * own capture time, never the time of the last attempted check. */
export function fullAccountWindow(usage, model, nowMs) {
  if (!usage) return null;
  let last = null;
  const consider = (reading, window, scope) => {
    if (!Number.isFinite(reading?.usedPercent) || reading.usedPercent < 100) return;
    const { capturedAtMs, resetsAtMs } = reading;
    if (!Number.isSafeInteger(capturedAtMs) || capturedAtMs > nowMs ||
        nowMs - capturedAtMs > USAGE_OBSERVATION_FRESH_FOR_SECONDS * 1000) return;
    const limit = { window, resetsAtMs, ...(scope === undefined ? {} : { scope }) };
    if (validAccountLimit(limit) && resetsAtMs > nowMs && (!last || resetsAtMs >= last.resetsAtMs)) last = limit;
  };
  const words = typeof model === "string" ? model.split(/[^a-zA-Z0-9]+/u).map((word) => word.toLowerCase()) : [];
  for (const reading of list(usage.modelWeekly)) {
    const family = typeof reading?.model === "string" && reading.model.match(/[a-zA-Z0-9]+/u)?.[0];
    if (family && words.includes(family.toLowerCase())) consider(reading, "weekly", reading.model);
  }
  const group = fullGroupWindow(usage, model, nowMs);
  if (group) consider(group, group.window, group.group);
  // Claude's general windows do not say whether extra usage covers them.
  // A known model limit takes precedence over such a reading.
  if (!last && !usage.credits?.unlimited && !(usage.credits?.balance > 0)) {
    consider(usage.fiveHour, "5h");
    consider(usage.weekly, "weekly");
  }
  return last;
}
