import { validAccountLimit } from "./launch-account.mjs";

/** As quota_family_word in provider_quota_group.rs. */
export function quotaFamilyWord(model) {
  const word = typeof model === "string" && model.match(/[a-zA-Z]+/u)?.[0].toLowerCase();
  return word && word.length > 1 ? word : null;
}

/** Agy names the model's first family word in exactly one quota group.
 * Shared with Rust through testdata/provider-quota-group-v1.json. */
export function quotaGroupForModel(model, groups) {
  const word = quotaFamilyWord(model);
  if (!word) return null;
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

/** As in ProviderLoginObservationV1::launch_limit, use only grows until a
 * reset. A full window holds however old its reading, and the latest reset
 * wins. Check each window's own capture time to exclude future readings. */
export function fullAccountWindow(usage, model, nowMs, { requireScopedLimit = false } = {}) {
  if (!usage) return null;
  let last = null;
  const observed = (reading) => Number.isSafeInteger(reading?.capturedAtMs) && reading.capturedAtMs <= nowMs;
  const consider = (reading, window, scope) => {
    if (!observed(reading) || !Number.isFinite(reading.usedPercent) || reading.usedPercent < 100) return;
    const { resetsAtMs } = reading;
    const limit = { window, resetsAtMs, ...(scope === undefined ? {} : { scope }) };
    if (validAccountLimit(limit) && resetsAtMs > nowMs && (!last || resetsAtMs > last.resetsAtMs)) last = limit;
  };
  const words = typeof model === "string" ? model.split(/[^a-zA-Z0-9]+/u).map((word) => word.toLowerCase()) : [];
  for (const reading of list(usage.modelWeekly)) {
    const family = typeof reading?.model === "string" && reading.model.match(/[a-zA-Z0-9]+/u)?.[0];
    if (family && words.includes(family.toLowerCase())) consider(reading, "weekly", reading.model);
  }
  const group = fullGroupWindow({ quotaGroups: usage.quotaGroups,
    groupWindows: list(usage.groupWindows).filter(observed) }, model, nowMs);
  if (group) consider(group, group.window, group.group);
  // A general window can extend a known stop even when it cannot prove one
  // alone. On ties keep the model's name, then prefer the week to five hours.
  if (requireScopedLimit && !last) return null;
  if (!usage.credits?.unlimited && !(usage.credits?.balance > 0)) {
    consider(usage.weekly, "weekly");
    consider(usage.fiveHour, "5h");
  }
  return last;
}
