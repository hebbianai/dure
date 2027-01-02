/**
 * Shared human due-time and duration parsing for CLI commands (`dure notify`
 * and `dure owe`). Local clock times step across DST transitions without
 * silently skipping or mis-resolving repeated hours.
 */

const UNIT_MS = Object.freeze({ s: 1000, m: 60_000, h: 3_600_000, d: 86_400_000 });
const FIVE_YEARS_MS = 5 * 366 * 86_400_000;

const MONTHS = Object.freeze({
  jan: 0, january: 0,
  feb: 1, february: 1,
  mar: 2, march: 2,
  apr: 3, april: 3,
  may: 4,
  jun: 5, june: 5,
  jul: 6, july: 6,
  aug: 7, august: 7,
  sep: 8, sept: 8, september: 8,
  oct: 9, october: 9,
  nov: 10, november: 10,
  dec: 11, december: 11,
});

/**
 * Parses a positive duration such as `30m`, `2h`, `1d`, or when
 * `allowCompound` is true, combinations like `1h30m` or `2d4h`.
 */
function parseDurationMs(raw, { allowCompound = false } = {}) {
  const trimmed = raw.trim();
  if (!allowCompound) {
    const parts = /^([1-9][0-9]*)([smhd])$/u.exec(trimmed);
    return parts ? Number(parts[1]) * UNIT_MS[parts[2]] : null;
  }
  const text = trimmed.toLowerCase();
  if (!/^(?:[1-9][0-9]*[smhd])+$/u.test(text)) return null;
  let total = 0;
  const seen = new Set();
  for (const match of text.matchAll(/([1-9][0-9]*)([smhd])/gu)) {
    const unit = match[2];
    if (seen.has(unit)) return null;
    seen.add(unit);
    total += Number(match[1]) * UNIT_MS[unit];
  }
  return Number.isSafeInteger(total) && total > 0 ? total : null;
}

/**
 * Finds the next local occurrence of `hour:minute` strictly after `now`,
 * stepping minute by minute so DST transitions resolve accurately.
 */
function nextLocalClockMs(hour, minute, now, maxAheadMs = 2 * UNIT_MS.d) {
  const next = now - (now % UNIT_MS.m) + UNIT_MS.m;
  for (let ms = next; ms <= now + maxAheadMs; ms += UNIT_MS.m) {
    const local = new Date(ms);
    if (local.getHours() === hour && local.getMinutes() === minute) {
      return ms;
    }
  }
  return null;
}

function matchesLocalWallClock(date, year, monthIndex, day, hour, minute, second) {
  return (
    date.getFullYear() === year
    && date.getMonth() === monthIndex
    && date.getDate() === day
    && date.getHours() === hour
    && date.getMinutes() === minute
    && date.getSeconds() === second
  );
}

/**
 * Resolves a local calendar date and clock time, rejecting invalid dates and
 * spring-forward gaps. During a DST fall-back repeated hour, if the first
 * occurrence is not after `afterMs` and the repeated standard-time occurrence
 * is after `afterMs`, returns the repeated occurrence.
 */
function buildValidatedLocalMs(year, monthIndex, day, hour, minute, second = 0, afterMs = null) {
  const first = new Date(year, monthIndex, day, hour, minute, second, 0);
  const firstMs = first.getTime();
  if (!Number.isFinite(firstMs) || !matchesLocalWallClock(first, year, monthIndex, day, hour, minute, second)) {
    return null;
  }
  if (afterMs !== null && firstMs <= afterMs) {
    const secondMs = firstMs + UNIT_MS.h;
    const repeated = new Date(secondMs);
    if (
      secondMs > afterMs
      && matchesLocalWallClock(repeated, year, monthIndex, day, hour, minute, second)
    ) {
      return secondMs;
    }
  }
  return firstMs;
}

function isValidCalendarDate(year, month, day) {
  const check = new Date(Date.UTC(year, month - 1, day));
  return (
    check.getUTCFullYear() === year
    && check.getUTCMonth() === month - 1
    && check.getUTCDate() === day
  );
}

function parseIsoWithZone(text) {
  const match = /^([0-9]{4})-([0-9]{2})-([0-9]{2})[tT ]([01][0-9]|2[0-3]):([0-5][0-9])(?::([0-5][0-9])(?:\.([0-9]{1,9}))?)?(?:[zZ]|([+-])([01][0-9]|2[0-3]):?([0-5][0-9]))$/u.exec(
    text,
  );
  if (!match) return null;
  if (!isValidCalendarDate(Number(match[1]), Number(match[2]), Number(match[3]))) {
    return null;
  }
  const normalized = text.replace(" ", "T");
  const ms = Date.parse(normalized);
  return Number.isFinite(ms) ? ms : null;
}

function parseLocalIso(text, now) {
  const match = /^([0-9]{4})-([0-9]{2})-([0-9]{2})[tT ]([01]?[0-9]|2[0-3]):([0-5][0-9])(?::([0-5][0-9]))?$/u.exec(text);
  if (!match) return null;
  return buildValidatedLocalMs(
    Number(match[1]),
    Number(match[2]) - 1,
    Number(match[3]),
    Number(match[4]),
    Number(match[5]),
    match[6] ? Number(match[6]) : 0,
    now,
  );
}

function parseMonthDayTime(text, now) {
  // Forms: "Jan 3 12:00", "Jan 3, 2027 12:00", "Jan 3 2027 12:00", "2027 Jan 3 12:00"
  const monthFirst = /^([A-Za-z]+)\s+([0-9]{1,2})(?:(?:,\s*|\s+)([0-9]{4}))?\s+([01]?[0-9]|2[0-3]):([0-5][0-9])(?::([0-5][0-9]))?$/u.exec(text);
  const yearFirst = monthFirst
    ? null
    : /^([0-9]{4})\s+([A-Za-z]+)\s+([0-9]{1,2})\s+([01]?[0-9]|2[0-3]):([0-5][0-9])(?::([0-5][0-9]))?$/u.exec(text);
  if (!monthFirst && !yearFirst) return null;
  const monthName = (monthFirst ? monthFirst[1] : yearFirst[2]).toLowerCase();
  const monthIndex = MONTHS[monthName];
  if (monthIndex === undefined) return null;
  const day = Number(monthFirst ? monthFirst[2] : yearFirst[3]);
  const explicitYear = monthFirst ? (monthFirst[3] ? Number(monthFirst[3]) : null) : Number(yearFirst[1]);
  const hour = Number(monthFirst ? monthFirst[4] : yearFirst[4]);
  const minute = Number(monthFirst ? monthFirst[5] : yearFirst[5]);
  const second = Number((monthFirst ? monthFirst[6] : yearFirst[6]) ?? 0);
  if (explicitYear !== null) {
    return buildValidatedLocalMs(explicitYear, monthIndex, day, hour, minute, second, now);
  }
  const currentYear = new Date(now).getFullYear();
  if (!isValidCalendarDate(currentYear, monthIndex + 1, day)) return null;
  const thisYear = buildValidatedLocalMs(currentYear, monthIndex, day, hour, minute, second, now);
  if (thisYear === null) {
    // Valid calendar date this year, so null indicates a nonexistent spring-forward DST hour.
    // Do not silently push it a full year ahead if that day has not already passed.
    const endOfDayThisYear = new Date(currentYear, monthIndex, day, 23, 59, 59, 999).getTime();
    if (endOfDayThisYear > now) return null;
  } else if (thisYear > now) {
    return thisYear;
  }
  return buildValidatedLocalMs(currentYear + 1, monthIndex, day, hour, minute, second, now);
}

function parseNamedDayTime(text, now) {
  const match = /^(today|tomorrow)\s+([01]?[0-9]|2[0-3]):([0-5][0-9])(?::([0-5][0-9]))?$/iu.exec(text);
  if (!match) return null;
  const base = new Date(now);
  const offsetDays = match[1].toLowerCase() === "tomorrow" ? 1 : 0;
  const target = new Date(base.getFullYear(), base.getMonth(), base.getDate() + offsetDays);
  return buildValidatedLocalMs(
    target.getFullYear(),
    target.getMonth(),
    target.getDate(),
    Number(match[2]),
    Number(match[3]),
    match[4] ? Number(match[4]) : 0,
    now,
  );
}

/**
 * Parses `dure notify --by TIME` / `--in DURATION` with its 7-day window and
 * strict zone-required date rule.
 */
export function parseNotifyDeadline({ by, in: within }, now, maxAheadMs) {
  if (by !== undefined && within !== undefined) return { usage: "Give --by or --in, not both." };
  let at;
  if (within !== undefined) {
    const duration = parseDurationMs(within, { allowCompound: false });
    if (duration === null) return { usage: "--in takes a duration such as 30m, 2h or 1d." };
    at = now + duration;
  } else {
    const text = by.trim();
    const clock = /^([01]?[0-9]|2[0-3]):([0-5][0-9])$/u.exec(text);
    if (clock) {
      at = nextLocalClockMs(Number(clock[1]), Number(clock[2]), now, maxAheadMs);
    } else if (/(?:[zZ]|[+-][0-9]{2}:?[0-9]{2})$/u.test(text)) {
      at = Date.parse(text);
    }
    if (!Number.isFinite(at)) {
      return {
        usage:
          "--by takes a time of day such as 18:00, or a date and time with its zone such as 2026-12-24T18:00+09:00.",
      };
    }
  }
  if (!(at > now) || at - now > maxAheadMs) {
    return { usage: "The time --by or --in gives is ahead, within the next 7 days." };
  }
  return { byMs: at };
}

/**
 * Parses `dure owe --due TIME` or `--in DURATION` into `{ dueAtMs }` or `{ usage }`.
 */
export function parseCommitmentDue({ due, in: within }, now = Date.now(), maxAheadMs = FIVE_YEARS_MS) {
  if (due !== undefined && within !== undefined) {
    return { usage: "Give --due or --in, not both." };
  }
  if (due === undefined && within === undefined) {
    return { usage: "Give --due TIME or --in DURATION." };
  }
  let at = null;
  if (within !== undefined) {
    const duration = parseDurationMs(within, { allowCompound: true });
    if (duration === null) {
      return { usage: "--in takes a duration such as 30m, 2h, 1h30m or 1d." };
    }
    at = now + duration;
  } else {
    const text = due.trim();
    if (text.startsWith("+")) {
      const duration = parseDurationMs(text.slice(1), { allowCompound: true });
      if (duration !== null) at = now + duration;
    }
    if (at === null) {
      const clock = /^([01]?[0-9]|2[0-3]):([0-5][0-9])$/u.exec(text);
      if (clock) {
        at = nextLocalClockMs(Number(clock[1]), Number(clock[2]), now, 2 * UNIT_MS.d);
      }
    }
    if (at === null) at = parseIsoWithZone(text);
    if (at === null) at = parseLocalIso(text, now);
    if (at === null) at = parseNamedDayTime(text, now);
    if (at === null) at = parseMonthDayTime(text, now);
    if (at === null || !Number.isFinite(at)) {
      return {
        usage:
          "--due takes a time such as 09:00, \"Jan 3 12:00\", \"2027-01-03 12:00\", \"tomorrow 09:00\", \"2027-01-03T12:00+09:00\" or +2h.",
      };
    }
  }
  if (!(at > now)) {
    return { usage: "The due time must be in the future." };
  }
  if (at - now > maxAheadMs) {
    return { usage: "The due time is too far ahead (at most 5 years)." };
  }
  return { dueAtMs: at };
}
