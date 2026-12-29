const WAIT_UNIT_MS = Object.freeze({ s: 1_000, m: 60_000, h: 3_600_000 });
const MAX_WAIT_FOR_ROOM_MS = 2 * 60 * 60 * 1_000;

/** Parses `--wait-for-room DURATION` (such as `30m` or `2h`, at most `2h`). */
export function parseWaitForRoom(value) {
  if (typeof value === "object" && value !== null && Number.isSafeInteger(value.ms) &&
      value.ms > 0 && value.ms <= MAX_WAIT_FOR_ROOM_MS && typeof value.label === "string") {
    return value;
  }
  const text = typeof value === "string" ? value.trim() : "";
  const parts = /^([1-9][0-9]*)([smh])$/u.exec(text);
  const ms = parts ? Number(parts[1]) * WAIT_UNIT_MS[parts[2]] : NaN;
  if (!Number.isSafeInteger(ms) || ms <= 0 || ms > MAX_WAIT_FOR_ROOM_MS) {
    throw new Error("--wait-for-room takes a duration such as 30m or 2h, up to 2h.");
  }
  return { ms, label: text };
}
