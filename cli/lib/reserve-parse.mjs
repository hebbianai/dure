import { missingOptionValue } from "./option-value.mjs";

const MIN_PRECEDENCE = -1000;
const MAX_PRECEDENCE = 1000;
const GENERATED_RESERVATION_ID = /^res-[0-9a-f]{16}$/u;

const WEEKDAYS = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
const WEEKDAY_ALIASES = Object.freeze({
  mon: "mon",
  monday: "mon",
  tue: "tue",
  tues: "tue",
  tuesday: "tue",
  wed: "wed",
  wednesday: "wed",
  thu: "thu",
  thur: "thu",
  thurs: "thu",
  thursday: "thu",
  fri: "fri",
  friday: "fri",
  sat: "sat",
  saturday: "sat",
  sun: "sun",
  sunday: "sun",
});

const DURATION_UNITS_MS = Object.freeze({
  s: 1_000,
  m: 60_000,
  h: 3_600_000,
  d: 86_400_000,
});

export const RESERVE_HELP = `dure reserve — reserve named shared resources with time windows and blackouts

  dure reserve <RESOURCE> --for <DURATION> [--from <ISO_TIME>] [--holder <NAME>]
               [--note <TEXT>] [--check] [--no-preempt] [--backend ID] [--json]
  dure reserve <RESOURCE> --until <ISO_TIME> [--from <ISO_TIME>] [--holder <NAME>]
               [--note <TEXT>] [--check] [--no-preempt] [--backend ID] [--json]
  dure reserve release <RESOURCE> [--holder <NAME> | --all] [--backend ID] [--json]
  dure reserve release (<RESERVATION_ID> | --id <RESERVATION_ID>) [--backend ID] [--json]
  dure reserve --release (<RESOURCE> [--holder <NAME> | --all] | <RESERVATION_ID> | --id <RESERVATION_ID>)
               [--backend ID] [--json]
  dure reservations [<RESOURCE|*>] [--backend ID] [--json]
  dure reserve list [<RESOURCE|*>] [--backend ID] [--json]

Owner-only standing blackout windows (UTC) and holder precedence (local host only):
  dure reserve blackout add <RESOURCE|*> <HH:MM-HH:MM> [--days <DAYS>]
               [--label <TEXT>] [--override-precedence <N>] [--id <ID>]
               [--backend ID] [--json]
  dure reserve blackout remove <BLACKOUT_ID> [--backend ID] [--json]
  dure reserve blackout list [<RESOURCE|*>] [--backend ID] [--json]
  dure reserve precedence set <HOLDER_OR_AGENT_ID> <RANK> [--resource <RESOURCE|*>]
               [--note <TEXT>] [--backend ID] [--json]
  dure reserve precedence remove <HOLDER_OR_AGENT_ID> [--resource <RESOURCE|*>]
               [--backend ID] [--json]
  dure reserve precedence list [<RESOURCE|*>] [--backend ID] [--json]

Ask "may I act on X now for N minutes?" with --for (e.g. 15m, 1h30m). Add
--check to test availability without recording a reservation. Exit status:
0 available / reserved, 3 blocked by a current holder or blackout, 2 invalid
usage, permission denied, or backend error.

Inside a Dure session, release <RESOURCE> releases only your own reservations.
As the owner, pass --holder NAME, --all, or a reservation ID.

Standing blackouts use UTC 24-hour times (HH:MM-HH:MM; cross-midnight such as
23:00-02:00 is supported). --days accepts daily, weekdays, weekends, or
comma-separated days/ranges (e.g. mon-fri,sun). Only the local owner can
configure blackouts or precedence (${MIN_PRECEDENCE} to ${MAX_PRECEDENCE}, default 0). For a Dure
agent, pass its immutable Agent ID (from dure runs show NAME). Preemption does
not notify the previous holder automatically; tell them with dure send.`;

function usage(message) {
  return new Error(`${message}\n\n${RESERVE_HELP}`);
}

/** Parses durations like "15m", "90s", "1h30m", "2d" into milliseconds. */
export function parseDurationMs(raw) {
  if (typeof raw !== "string" || raw.trim() === "") {
    throw usage("Duration must use units such as 30s, 15m, 1h30m, or 1d.");
  }
  const text = raw.trim().toLowerCase();
  const token = /(\d+)([smhd])/gu;
  let total = 0;
  let consumed = 0;
  for (const match of text.matchAll(token)) {
    if (match.index !== consumed) {
      throw usage(`Invalid duration '${raw}'. Use units such as 30s, 15m, 1h30m, or 1d.`);
    }
    consumed += match[0].length;
    const amount = Number(match[1]);
    if (!Number.isSafeInteger(amount) || amount <= 0) {
      throw usage(`Invalid duration '${raw}'.`);
    }
    total += amount * DURATION_UNITS_MS[match[2]];
    if (!Number.isSafeInteger(total)) {
      throw usage(`Duration '${raw}' is too large.`);
    }
  }
  if (consumed !== text.length || total <= 0) {
    throw usage(`Invalid duration '${raw}'. Use units such as 30s, 15m, 1h30m, or 1d.`);
  }
  return total;
}

/** Parses an ISO-8601 timestamp with timezone offset or Z into epoch ms. */
function parseIsoTimestampMs(flag, raw) {
  if (typeof raw !== "string" || raw.trim() === "") {
    throw usage(`${flag} needs an ISO-8601 timestamp such as 2027-01-02T15:00:00Z.`);
  }
  const trimmed = raw.trim();
  if (!/(?:[Zz]|[+-]\d{2}:?\d{2})$/u.test(trimmed)) {
    throw usage(`${flag} must include a timezone offset or Z (for example 2027-01-02T15:00:00Z).`);
  }
  const parsed = Date.parse(trimmed);
  if (!Number.isFinite(parsed)) {
    throw usage(`Invalid timestamp '${raw}' for ${flag}.`);
  }
  return parsed;
}

/** Parses a UTC blackout window like "14:20-15:04" or "23:00-02:00UTC". */
export function parseUtcWindow(raw) {
  if (typeof raw !== "string") {
    throw usage("Blackout window must be HH:MM-HH:MM in UTC (for example 14:20-15:04).");
  }
  const cleaned = raw.trim().replace(/\s*UTC$/iu, "");
  const match = /^(\d{1,2}):(\d{2})\s*[-–]\s*(\d{1,2}):(\d{2})$/u.exec(cleaned);
  if (!match) {
    throw usage(`Invalid UTC window '${raw}'. Expected HH:MM-HH:MM (for example 14:20-15:04).`);
  }
  const startH = Number(match[1]);
  const startM = Number(match[2]);
  const endH = Number(match[3]);
  const endM = Number(match[4]);
  if (startH > 23 || startM > 59) {
    throw usage(`Invalid start time in '${raw}'. Use 00:00 through 23:59 UTC.`);
  }
  if ((endH > 24 || endM > 59) || (endH === 24 && endM !== 0)) {
    throw usage(`Invalid end time in '${raw}'. Use 00:01 through 24:00 UTC.`);
  }
  const startMinuteUtc = startH * 60 + startM;
  let endMinuteUtc = endH * 60 + endM;
  if (endMinuteUtc === 0 && startMinuteUtc > 0) {
    endMinuteUtc = 1440;
  }
  if (endMinuteUtc === 0 || startMinuteUtc === endMinuteUtc) {
    throw usage(`Blackout window '${raw}' must have distinct start and end times.`);
  }
  return { startMinuteUtc, endMinuteUtc };
}

/** Parses weekday selectors ("daily", "weekdays", "weekends", "mon-fri,sun"). */
export function parseWeekdays(raw) {
  if (raw === undefined) return [];
  const text = raw.trim().toLowerCase();
  if (!text || text === "daily" || text === "all" || text === "everyday") return [];
  if (text === "weekdays") return ["mon", "tue", "wed", "thu", "fri"];
  if (text === "weekends") return ["sat", "sun"];

  const selected = new Set();
  for (const part of text.split(",")) {
    const item = part.trim();
    if (!item) throw usage(`Invalid --days value '${raw}'.`);
    const range = item.split("-");
    if (range.length === 1) {
      const day = WEEKDAY_ALIASES[item];
      if (!day) throw usage(`Unknown weekday '${item}' in --days.`);
      selected.add(day);
    } else if (range.length === 2) {
      const from = WEEKDAY_ALIASES[range[0].trim()];
      const to = WEEKDAY_ALIASES[range[1].trim()];
      if (!from || !to) throw usage(`Unknown weekday range '${item}' in --days.`);
      let idx = WEEKDAYS.indexOf(from);
      const end = WEEKDAYS.indexOf(to);
      for (let guard = 0; guard < 7; guard += 1) {
        selected.add(WEEKDAYS[idx]);
        if (idx === end) break;
        idx = (idx + 1) % 7;
      }
    } else {
      throw usage(`Invalid --days range '${item}'.`);
    }
  }
  if (selected.size === 7) return [];
  return WEEKDAYS.filter((day) => selected.has(day));
}

function parseRank(flag, raw) {
  if (typeof raw !== "string" || !/^-?\d+$/u.test(raw.trim())) {
    throw usage(`${flag} must be an integer between ${MIN_PRECEDENCE} and ${MAX_PRECEDENCE}.`);
  }
  const value = Number(raw.trim());
  if (!Number.isSafeInteger(value) || value < MIN_PRECEDENCE || value > MAX_PRECEDENCE) {
    throw usage(`${flag} must be between ${MIN_PRECEDENCE} and ${MAX_PRECEDENCE}.`);
  }
  return value;
}

function takeValue(args, index, flag, label) {
  const value = args[index + 1];
  if (value === undefined) throw new Error(missingOptionValue(flag, label));
  if (value.startsWith("--")) throw usage(`${flag} needs a value.`);
  return value;
}

function takeCommonFlag(args, index, state) {
  const arg = args[index];
  if (["--help", "-h", "help"].includes(arg)) {
    state.help = true;
    return 1;
  }
  if (arg === "--json") {
    state.json = true;
    return 1;
  }
  if (arg === "--backend") {
    if (state.backend !== undefined) throw usage("--backend was given twice.");
    state.backend = takeValue(args, index, "--backend");
    return 2;
  }
  return 0;
}

function parseCommonList(args, section) {
  const common = { json: false, backend: undefined, help: false };
  let resource;
  for (let i = 0; i < args.length; i += 1) {
    const taken = takeCommonFlag(args, i, common);
    if (common.help) return { action: "help" };
    if (taken > 0) { i += taken - 1; continue; }
    const arg = args[i];
    if (arg.startsWith("--")) throw usage(`Unknown option ${arg}.`);
    if (resource !== undefined) throw usage("Name at most one resource.");
    resource = arg;
  }
  return { action: "list", section, resource, backend: common.backend, json: common.json };
}

function parseRelease(args) {
  const common = { json: false, backend: undefined, help: false };
  let target;
  let id;
  let holder;
  let all = false;
  for (let i = 0; i < args.length; i += 1) {
    const taken = takeCommonFlag(args, i, common);
    if (common.help) return { action: "help" };
    if (taken > 0) { i += taken - 1; continue; }
    const arg = args[i];
    if (arg === "--all") { all = true; continue; }
    if (arg === "--id") {
      if (id !== undefined) throw usage("--id was given twice.");
      id = takeValue(args, i, "--id", "a reservation ID");
      i += 1;
      continue;
    }
    if (arg === "--holder") {
      if (holder !== undefined) throw usage("--holder was given twice.");
      holder = takeValue(args, i, "--holder", "a holder name");
      i += 1;
      continue;
    }
    if (arg.startsWith("--")) throw usage(`Unknown option ${arg} for dure reserve release.`);
    if (target !== undefined) throw usage("Name at most one reservation ID or resource to release.");
    target = arg;
  }
  if (id !== undefined && target !== undefined) {
    throw usage("Use either --id or a positional resource/ID, not both.");
  }
  if (id === undefined && target === undefined) {
    throw usage("Name the reservation ID or resource to release.");
  }
  const reservationId = id ?? (GENERATED_RESERVATION_ID.test(target) ? target : undefined);
  const resource = reservationId === undefined ? target : undefined;
  if (reservationId !== undefined && (holder !== undefined || all)) {
    throw usage("--holder and --all apply only when releasing by resource name.");
  }
  if (all && holder !== undefined) {
    throw usage("Use either --holder or --all, not both.");
  }
  return {
    action: "release",
    reservationId,
    resource,
    holder,
    all,
    backend: common.backend,
    json: common.json,
  };
}

function parseBlackout(args) {
  const [sub, ...rest] = args;
  if (!sub || ["--help", "-h", "help"].includes(sub)) return { action: "help" };
  if (sub === "list") return parseCommonList(rest, "blackouts");
  if (sub === "remove" || sub === "rm" || sub === "delete") {
    const common = { json: false, backend: undefined, help: false };
    let blackoutId;
    for (let i = 0; i < rest.length; i += 1) {
      const taken = takeCommonFlag(rest, i, common);
      if (common.help) return { action: "help" };
      if (taken > 0) { i += taken - 1; continue; }
      const arg = rest[i];
      if (arg.startsWith("--")) throw usage(`Unknown option ${arg} for dure reserve blackout remove.`);
      if (blackoutId !== undefined) throw usage("Name exactly one blackout ID to remove.");
      blackoutId = arg;
    }
    if (!blackoutId) throw usage("Name the blackout ID to remove.");
    return { action: "blackout_remove", blackoutId, backend: common.backend, json: common.json };
  }
  if (sub !== "add" && sub !== "set") {
    throw usage(`Unknown blackout subcommand '${sub}'. Use add, remove, or list.`);
  }
  const common = { json: false, backend: undefined, help: false };
  let resource;
  let windowRaw;
  let days;
  let label;
  let overrideMinPrecedence;
  let blackoutId;
  for (let i = 0; i < rest.length; i += 1) {
    const taken = takeCommonFlag(rest, i, common);
    if (common.help) return { action: "help" };
    if (taken > 0) { i += taken - 1; continue; }
    const arg = rest[i];
    if (arg === "--days") {
      if (days !== undefined) throw usage("--days was given twice.");
      days = takeValue(rest, i, "--days", "weekdays");
      i += 1;
      continue;
    }
    if (arg === "--label" || arg === "--note") {
      if (label !== undefined) throw usage(`${arg} was given twice.`);
      label = takeValue(rest, i, arg, "a label");
      i += 1;
      continue;
    }
    if (arg === "--override-precedence") {
      if (overrideMinPrecedence !== undefined) throw usage("--override-precedence was given twice.");
      overrideMinPrecedence = parseRank("--override-precedence", takeValue(rest, i, arg, "a precedence rank"));
      i += 1;
      continue;
    }
    if (arg === "--id") {
      if (blackoutId !== undefined) throw usage("--id was given twice.");
      blackoutId = takeValue(rest, i, "--id", "a blackout ID");
      i += 1;
      continue;
    }
    if (arg === "--tz") {
      const tz = takeValue(rest, i, "--tz", "UTC");
      if (tz.trim().toUpperCase() !== "UTC") {
        throw usage("Standing blackout windows currently support UTC only (--tz UTC).");
      }
      i += 1;
      continue;
    }
    if (arg.startsWith("--")) throw usage(`Unknown option ${arg} for dure reserve blackout add.`);
    if (resource === undefined) { resource = arg; continue; }
    if (windowRaw === undefined) { windowRaw = arg; continue; }
    throw usage(`Unexpected argument '${arg}' for dure reserve blackout add.`);
  }
  if (!resource || !windowRaw) {
    throw usage("Usage: dure reserve blackout add <RESOURCE|*> <HH:MM-HH:MM> [--days ...] [--label ...]");
  }
  const { startMinuteUtc, endMinuteUtc } = parseUtcWindow(windowRaw);
  const daysOfWeek = parseWeekdays(days);
  return {
    action: "blackout_put",
    blackoutId,
    resource,
    daysOfWeek,
    startMinuteUtc,
    endMinuteUtc,
    overrideMinPrecedence,
    label,
    backend: common.backend,
    json: common.json,
  };
}

function parsePrecedence(args) {
  const [sub, ...rest] = args;
  if (!sub || ["--help", "-h", "help"].includes(sub)) return { action: "help" };
  if (sub === "list") return parseCommonList(rest, "precedence");
  if (sub !== "set" && sub !== "remove" && sub !== "rm" && sub !== "delete") {
    throw usage(`Unknown precedence subcommand '${sub}'. Use set, remove, or list.`);
  }
  const isRemove = sub !== "set";
  const common = { json: false, backend: undefined, help: false };
  let holder;
  let rankRaw;
  let resource = "*";
  let resourceSet = false;
  let note;
  for (let i = 0; i < rest.length; i += 1) {
    const taken = takeCommonFlag(rest, i, common);
    if (common.help) return { action: "help" };
    if (taken > 0) { i += taken - 1; continue; }
    const arg = rest[i];
    if (arg === "--resource") {
      if (resourceSet) throw usage("--resource was given twice.");
      resource = takeValue(rest, i, "--resource", "a resource name or *");
      resourceSet = true;
      i += 1;
      continue;
    }
    if (arg === "--note" && !isRemove) {
      if (note !== undefined) throw usage("--note was given twice.");
      note = takeValue(rest, i, "--note", "a note");
      i += 1;
      continue;
    }
    if (arg.startsWith("--")) {
      throw usage(`Unknown option ${arg} for dure reserve precedence ${isRemove ? "remove" : "set"}.`);
    }
    if (holder === undefined) { holder = arg; continue; }
    if (!isRemove && rankRaw === undefined) { rankRaw = arg; continue; }
    throw usage(`Unexpected argument '${arg}'.`);
  }
  if (isRemove) {
    if (!holder) throw usage("Usage: dure reserve precedence remove <HOLDER> [--resource <RESOURCE|*>]");
    return { action: "precedence_remove", resource, holder, backend: common.backend, json: common.json };
  }
  if (!holder || rankRaw === undefined) {
    throw usage("Usage: dure reserve precedence set <HOLDER> <RANK> [--resource <RESOURCE|*>]");
  }
  const precedence = parseRank("RANK", rankRaw);
  return {
    action: "precedence_set",
    resource,
    holder,
    precedence,
    note,
    backend: common.backend,
    json: common.json,
  };
}

/** Parses `dure reserve ...` and `dure reservations ...`. */
export function parseReserveCommand(command, args) {
  if (command === "reservations") {
    return parseCommonList(args, "all");
  }
  if (args.length === 0 || ["--help", "-h", "help"].includes(args[0])) {
    return { action: "help" };
  }
  if (args[0] === "list") return parseCommonList(args.slice(1), "all");
  if (args[0] === "release") return parseRelease(args.slice(1));
  if (args[0] === "blackout" || args[0] === "blackouts") return parseBlackout(args.slice(1));
  if (args[0] === "precedence") return parsePrecedence(args.slice(1));
  if (args.includes("--release")) {
    return parseRelease(args.filter((arg) => arg !== "--release"));
  }

  const common = { json: false, backend: undefined, help: false };
  let resource;
  let durationMs;
  let startsAtMs;
  let endsAtMs;
  let holder;
  let note;
  let check = false;
  let preempt = true;
  for (let i = 0; i < args.length; i += 1) {
    const taken = takeCommonFlag(args, i, common);
    if (common.help) return { action: "help" };
    if (taken > 0) { i += taken - 1; continue; }
    const arg = args[i];
    if (arg === "--check") { check = true; continue; }
    if (arg === "--no-preempt") { preempt = false; continue; }
    if (arg === "--for") {
      if (durationMs !== undefined) throw usage("--for was given twice.");
      durationMs = parseDurationMs(takeValue(args, i, "--for", "a duration"));
      i += 1;
      continue;
    }
    if (arg === "--from") {
      if (startsAtMs !== undefined) throw usage("--from was given twice.");
      startsAtMs = parseIsoTimestampMs("--from", takeValue(args, i, "--from", "an ISO timestamp"));
      i += 1;
      continue;
    }
    if (arg === "--until") {
      if (endsAtMs !== undefined) throw usage("--until was given twice.");
      endsAtMs = parseIsoTimestampMs("--until", takeValue(args, i, "--until", "an ISO timestamp"));
      i += 1;
      continue;
    }
    if (arg === "--holder") {
      if (holder !== undefined) throw usage("--holder was given twice.");
      holder = takeValue(args, i, "--holder", "a holder name");
      i += 1;
      continue;
    }
    if (arg === "--note") {
      if (note !== undefined) throw usage("--note was given twice.");
      note = takeValue(args, i, "--note", "a note");
      i += 1;
      continue;
    }
    if (arg.startsWith("--")) throw usage(`Unknown option ${arg}.`);
    if (resource !== undefined) throw usage("Name exactly one resource to reserve.");
    resource = arg;
  }
  if (!resource) throw usage("Name the resource to reserve (for example dure reserve staging-db --for 15m).");
  if (durationMs !== undefined && endsAtMs !== undefined) {
    throw usage("Use either --for or --until, not both.");
  }
  if (durationMs === undefined && endsAtMs === undefined) {
    throw usage("Say how long with --for DURATION (for example --for 15m) or --until ISO_TIME.");
  }
  return {
    action: check ? "check" : "reserve",
    resource,
    durationMs,
    startsAtMs,
    endsAtMs,
    holder,
    note,
    preempt,
    backend: common.backend,
    json: common.json,
  };
}
