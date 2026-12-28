/**
 * Single owner of signed-out observation parsing, merging, provider display
 * names, and clock formatting shared by the CLI, desktop app, and mobile app.
 * Facts only — states when Dure first observed the sign-out and the last
 * signed-out fact it saw, without guessing why it happened.
 */

import { PROVIDERS } from "./provider-catalog.mjs";

const SIGNED_OUT_OBSERVATION_PRIORITY = Object.freeze({
  login_refused: 4,
  login_expired: 3,
  not_signed_in: 2,
  no_stored_login: 1,
});

const OBSERVATIONS = new Set(Object.keys(SIGNED_OUT_OBSERVATION_PRIORITY));

export const CHECK_ERROR_SIGNED_OUT = Object.freeze({
  claude_usage_login_rejected: "login_refused",
  codex_usage_login_expired: "login_expired",
  grok_usage_not_signed_in: "not_signed_in",
  claude_usage_not_signed_in: "no_stored_login",
  codex_usage_not_signed_in: "no_stored_login",
  antigravity_usage_not_signed_in: "no_stored_login",
});

/** Sign-in end dates are shown once within a week (7 days). */
export const SIGN_IN_EXPIRES_SOON_MS = 7 * 24 * 60 * 60 * 1000;

function validEpochMs(value) {
  return typeof value === "number" && Number.isSafeInteger(value) && value > 0 ? value : null;
}

/** Parses a sign-in end timestamp (epoch milliseconds), or null when absent/invalid. */
export function parseLoginExpiresAtMs(value) {
  return validEpochMs(value);
}

/** Whether a sign-in end date is still ahead and within the 7-day notice window. */
export function isLoginExpiringSoon(expiresAtMs, nowMs = Date.now()) {
  const valid = validEpochMs(expiresAtMs);
  return valid !== null && valid > nowMs && valid - nowMs <= SIGN_IN_EXPIRES_SOON_MS;
}

/** Formats the calendar day a sign-in ends ("January 3", "1월 3일", etc.).
 * Providers like Claude name a span of days, so Dure names the first day. */
export function formatLoginExpiryDate(expiresAtMs, locale) {
  return new Intl.DateTimeFormat(locale, { month: "long", day: "numeric" }).format(new Date(expiresAtMs));
}

/** Formats the lowercase inline row segment for `dure accounts list`:
 * `"sign-in ends January 3"`, or null when absent, past, or over a week away. */
export function formatLoginExpiryRow(expiresAtMs, nowMs = Date.now()) {
  if (!isLoginExpiringSoon(expiresAtMs, nowMs)) return null;
  return `sign-in ends ${formatLoginExpiryDate(expiresAtMs, "en-US")}`;
}

function parseSignedOutObservation(value) {
  return typeof value === "string" && OBSERVATIONS.has(value) ? value : null;
}

/** Parses a signed-out payload from either camelCase (`provider_recovery.get`,
 * `LoginUsageV1`) or snake_case (`dure-hub-protocol`) wire shapes. */
export function parseSignedOutDetail(value) {
  if (!value || typeof value !== "object") return null;
  const sinceMs = validEpochMs(value.sinceMs ?? value.since_ms);
  const lastSeen = parseSignedOutObservation(value.lastSeen ?? value.last_seen);
  if (sinceMs === null && lastSeen === null) return null;
  return { sinceMs, lastSeen };
}

/** Fallback mapping from a usage check failure code when reading from an
 * older backend or snapshot that does not carry `signedOut`. */
export function signedOutFromCheckError(error, checkedAtMs) {
  if (!error || !Object.hasOwn(CHECK_ERROR_SIGNED_OUT, error)) return null;
  return { sinceMs: validEpochMs(checkedAtMs), lastSeen: CHECK_ERROR_SIGNED_OUT[error] };
}

/** Merges multiple signed-out observations for the same stretch, keeping the
 * earliest known timestamp and the most direct observation. */
export function mergeSignedOutDetails(...details) {
  let sinceMs = null;
  let lastSeen = null;
  for (const detail of details) {
    if (!detail) continue;
    if (detail.sinceMs !== null) {
      sinceMs = sinceMs === null ? detail.sinceMs : Math.min(sinceMs, detail.sinceMs);
    }
    if (
      detail.lastSeen !== null &&
      (lastSeen === null ||
        SIGNED_OUT_OBSERVATION_PRIORITY[detail.lastSeen] >=
          SIGNED_OUT_OBSERVATION_PRIORITY[lastSeen])
    ) {
      lastSeen = detail.lastSeen;
    }
  }
  if (sinceMs === null && lastSeen === null) return null;
  return { sinceMs, lastSeen };
}

/** Whether a signed-out detail carries a timestamp or observation. */
export function hasSignedOutContext(detail) {
  return detail != null && (detail.sinceMs !== null || detail.lastSeen !== null);
}

/** Maps a provider ID to its catalog display label ("Claude Code", "Codex", ...),
 * falling back to `fallback` for an ID the catalog does not know. */
export function signedOutProviderDisplayName(provider, fallback = "The provider") {
  const trimmed = typeof provider === "string" ? provider.trim() : "";
  if (!trimmed) return fallback;
  const key = trimmed.toLowerCase();
  return Object.hasOwn(PROVIDERS, key) ? PROVIDERS[key].label : fallback;
}

/** Formats the time an account became signed out: clock time alone when on
 * the same local day as `nowMs`, otherwise short date + time. */
export function formatSignedOutTime(sinceMs, locale, nowMs = Date.now()) {
  const at = new Date(sinceMs);
  const now = new Date(nowMs);
  const sameYear = at.getFullYear() === now.getFullYear();
  const sameDay = sameYear && at.getMonth() === now.getMonth() && at.getDate() === now.getDate();
  const options = sameDay
    ? { hour: "numeric", minute: "2-digit" }
    : sameYear
      ? { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" }
      : { year: "numeric", month: "short", day: "numeric", hour: "numeric", minute: "2-digit" };
  return new Intl.DateTimeFormat(locale, options).format(at);
}

/** Formats the lowercase inline row segment for `dure accounts list`:
 * `"signed out since 10:41 PM"` or `"signed out"`. */
export function formatSignedOutRow(detail, nowMs = Date.now()) {
  return detail?.sinceMs != null
    ? `signed out since ${formatSignedOutTime(detail.sinceMs, "en-US", nowMs)}`
    : "signed out";
}

/** Formats the observed signed-out fact as a CLI note line under the row
 * (no trailing period, matching other account notes), or null when unknown. */
export function formatSignedOutNote(detail, providerId) {
  const provider = signedOutProviderDisplayName(providerId, "The provider");
  switch (detail?.lastSeen) {
    case "login_refused":
      return `${provider} refused the sign-in`;
    case "login_expired":
      return "The sign-in expired";
    case "not_signed_in":
      return `${provider} says it isn't signed in`;
    case "no_stored_login":
      return "No sign-in is stored for it";
    default:
      return null;
  }
}
