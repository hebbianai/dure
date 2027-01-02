const WAIT_UNIT_MS = Object.freeze({ s: 1_000, m: 60_000, h: 3_600_000 });
const MAX_WAIT_FOR_ROOM_MS = 2 * 60 * 60 * 1_000;
const MAX_UNREAD_LIMIT_MS = 24 * 60 * 60 * 1_000;

/** Parses a positive whole-unit duration (`Ns`, `Nm`, `Nh`) up to `maxMs`. */
export function parseWaitDuration(value, { flag, maxMs, maxLabel, example }) {
  if (typeof value === "object" && value !== null && Number.isSafeInteger(value.ms) &&
      value.ms > 0 && value.ms <= maxMs && typeof value.label === "string") {
    return value;
  }
  const text = typeof value === "string" ? value.trim() : "";
  const parts = /^([1-9][0-9]*)([smh])$/u.exec(text);
  const ms = parts ? Number(parts[1]) * WAIT_UNIT_MS[parts[2]] : NaN;
  if (!Number.isSafeInteger(ms) || ms <= 0 || ms > maxMs) {
    throw new Error(`${flag} takes a duration such as ${example}, up to ${maxLabel}.`);
  }
  return { ms, label: text };
}

/** Parses `--wait-for-room DURATION` (such as `30m` or `2h`, at most `2h`). */
export function parseWaitForRoom(value) {
  return parseWaitDuration(value, {
    flag: "--wait-for-room", maxMs: MAX_WAIT_FOR_ROOM_MS, maxLabel: "2h", example: "30m or 2h",
  });
}

/** Parses `--unread-limit DURATION` (such as `15m` or `1h`, at most `24h`). */
export function parseUnreadLimit(value) {
  return parseWaitDuration(value, {
    flag: "--unread-limit", maxMs: MAX_UNREAD_LIMIT_MS, maxLabel: "24h", example: "15m or 1h",
  });
}
