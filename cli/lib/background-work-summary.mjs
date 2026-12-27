import { record } from "./contracts/wire-validation.mjs";

/** The background work a busy refusal names: what the backend read from the
 * provider's own records for a session the Host reports busy, both the work
 * running in it and the cron jobs it scheduled to run later. It is advisory;
 * the refusal itself rests on the Host's fact. Labels are model-written
 * descriptions and schedules, never commands or prompts, so they are bounded
 * and stripped of control characters here at the boundary. A malformed
 * summary is dropped whole. */
const MAX_BACKGROUND_WORK_ITEMS = 16;
const MAX_LABEL_LENGTH = 120;
const ID = /^[\w.:+-]{1,128}$/;
const KINDS = ["subagent", "workflow", "shell", "monitor"];
const COUNTS = { subagent: "subagents", workflow: "workflows", shell: "shells", monitor: "monitors" };

const count = (value) => Number.isSafeInteger(value) && value >= 0;

function label(value) {
  if (typeof value !== "string") return null;
  const clean = value.replace(/[\u0000-\u001f\u007f-\u009f]+/g, " ").trim();
  if (!clean) return null;
  const chars = [...clean];
  return chars.length > MAX_LABEL_LENGTH ? `${chars.slice(0, MAX_LABEL_LENGTH - 1).join("")}…` : clean;
}

function normalizeScheduled(value = []) {
  if (!Array.isArray(value)) return undefined;
  const scheduled = [];
  for (const prompt of value.slice(0, MAX_BACKGROUND_WORK_ITEMS)) {
    if (!record(prompt) || typeof prompt.id !== "string" || !ID.test(prompt.id) ||
        typeof prompt.recurring !== "boolean" || !count(prompt.createdUnixMs)) return undefined;
    scheduled.push({ id: prompt.id, schedule: label(prompt.schedule), recurring: prompt.recurring,
      createdUnixMs: prompt.createdUnixMs });
  }
  return scheduled;
}

export function normalizeBackgroundWork(value) {
  if (!record(value) || !Array.isArray(value.items) || !record(value.counts)) return undefined;
  const scheduled = normalizeScheduled(value.scheduled);
  if (!scheduled) return undefined;
  const counts = {};
  for (const key of Object.values(COUNTS)) {
    if (!count(value.counts[key])) return undefined;
    counts[key] = value.counts[key];
  }
  const items = [];
  for (const item of value.items.slice(0, MAX_BACKGROUND_WORK_ITEMS)) {
    if (!record(item) || typeof item.id !== "string" || !ID.test(item.id) ||
        !KINDS.includes(item.kind) || !count(item.startedUnixMs)) return undefined;
    items.push({ id: item.id, kind: item.kind, label: label(item.label), startedUnixMs: item.startedUnixMs });
  }
  if (items.length === 0 && scheduled.length === 0) return undefined;
  const total = Object.values(counts).reduce((sum, value) => sum + value, 0);
  return { items, counts, truncated: total > items.length, ...(scheduled.length ? { scheduled,
    ...(typeof value.scheduledOnly === "boolean" ? { scheduledOnly: value.scheduledOnly } : {}) } : {}) };
}

/** Lines for a switch whose new session could not be told what the previous
 * one had scheduled: its first prompt says so, and a Chat session or one that
 * had to be restarted takes none. Empty when nothing was scheduled. */
export const scheduledUntold = (receipt) => receipt?.scheduledBeforeRestart
  ? ["It had work scheduled for later, and the new session was not told: " +
    "ask it to check CronList and to set any ScheduleWakeup again."] : [];

/** Text lines for a normalized summary. `includeScheduled` omits cron jobs
 * when something else holds the session and they are not blockers (#4644). */
export function formatBackgroundWork(work, { includeScheduled = true } = {}) {
  return [
    ...(work.items.length ? runningLines(work) : []),
    ...(includeScheduled && work.scheduled?.length ? scheduledLines(work.scheduled) : []),
  ];
}

/** One running item in words: its kind, its ID and what its model called it. */
export const workLabel = ({ kind, id, label: words }) => `${kind} ${id}${words ? `: ${words}` : ""}`;

function runningLines(work) {
  const total = Object.values(work.counts).reduce((sum, value) => sum + value, 0);
  const kinds = KINDS.flatMap((kind) => {
    const value = work.counts[COUNTS[kind]];
    return value ? [`${value} ${value === 1 ? kind : COUNTS[kind]}`] : [];
  });
  return [
    `Still running in the session${kinds.length ? ` (${kinds.join(", ")})` : ""}:`,
    ...work.items.map((item) => `  ${workLabel(item)}`),
    ...(total > work.items.length ? [`  …and ${total - work.items.length} more`] : []),
  ];
}

function scheduledLines(scheduled) {
  const recurring = scheduled.filter((prompt) => prompt.recurring).length;
  const kinds = [[recurring, "recurring"], [scheduled.length - recurring, "one-time"]]
    .flatMap(([value, kind]) => value ? [`${value} ${kind}`] : []);
  return [
    `Scheduled in the session (${kinds.join(", ")}):`,
    ...scheduled.map((prompt) =>
      `  cron ${prompt.id}${prompt.schedule ? `: ${prompt.schedule}` : ""} (${prompt.recurring ? "recurring" : "one-time"})`),
  ];
}
