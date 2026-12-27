/**
 * Single owner of signed-out observation parsing, merging, provider display
 * names, and clock formatting shared by the CLI, desktop app, and mobile app.
 * Facts only — states when Dure first observed the sign-out and the last
 * signed-out fact it saw, without guessing why it happened.
 */

export const SIGNED_OUT_OBSERVATION_PRIORITY = Object.freeze({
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

const PROVIDER_DISPLAY_NAMES = Object.freeze({
  claude: "Claude",
  codex: "Codex",
  antigravity: "Antigravity",
  grok: "Grok",
  gemini: "Gemini",
  qwen: "Qwen",
  opencode: "OpenCode",
  openclaude: "OpenClaude",
  kilo: "Kilo",
  pi: "Pi",
});

function validEpochMs(value) {
  return typeof value === "number" && Number.isSafeInteger(value) && value > 0 ? value : null;
}

export function parseSignedOutObservation(value) {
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

/** Maps a provider ID to its concise display name ("Claude", "Codex", ...). */
export function signedOutProviderDisplayName(provider, fallback = "The provider") {
  const trimmed = typeof provider === "string" ? provider.trim() : "";
  if (!trimmed) return fallback;
  const key = trimmed.toLowerCase();
  return Object.hasOwn(PROVIDER_DISPLAY_NAMES, key) ? PROVIDER_DISPLAY_NAMES[key] : trimmed;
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

/** Formats the canonical English signed-out line for CLI output. */
export function formatSignedOutEnglish(detail, providerId, nowMs = Date.now()) {
  const provider = signedOutProviderDisplayName(providerId, "The provider");
  const time = detail?.sinceMs != null ? formatSignedOutTime(detail.sinceMs, "en-US", nowMs) : null;
  const observation =
    detail?.lastSeen === "login_refused"
      ? `${provider} refused the sign-in.`
      : detail?.lastSeen === "login_expired"
        ? "The sign-in expired."
        : detail?.lastSeen === "not_signed_in"
          ? `${provider} reported it is not signed in.`
          : detail?.lastSeen === "no_stored_login"
            ? "No sign-in stored."
            : null;
  if (time && observation) return `Signed out since ${time}. ${observation}`;
  if (time) return `Signed out since ${time}.`;
  if (observation) return `Signed out. ${observation}`;
  return "Signed out";
}
