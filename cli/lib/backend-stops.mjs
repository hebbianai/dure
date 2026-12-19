// What stops with a backend: its agents, schedules, phones and teams. The plan
// of a removal shows them, on the computer that asks, and the removal asks
// again on the server right before it stops the backend. One reading for both,
// so that neither takes for nothing what the other sees. A list that can't be
// read whole is null, never empty.

import { createHash } from "node:crypto";
import { hostText } from "./backend-install-host.mjs";
import { collectScheduleCommand } from "./schedule-client.mjs";
import { collectFilteredSessionQuery } from "./session-census.mjs";

// As long as the session and schedule listings allow a request to take.
const REQUEST_DEADLINE_MS = 10_000;
export const PHONE_HUB_CAPABILITY = "phone_hub.v1";
/** A hub that can be turned off, which tells its phones (#2247). */
const HUB_OFF_FEATURE = "host_off.v1";

/** The code the backend refused with, or the transport's own. */
export const refusalCode = (error) => error?.details?.code ?? error?.code;

/** A name from the server as a terminal may print it: on one line, without
 * control characters. */
export const shown = (value) => hostText(value) || "unnamed";

/** Every session there, terminal and Chat, whichever computer started it, over
 * every page of the listing; null when one could be missing from it. */
async function sessionsThere({ profile, request: requestBackend }) {
  const report = await collectFilteredSessionQuery(
    {
      backend: { profile },
      requestBackend,
      deadlineMs: REQUEST_DEADLINE_MS,
    },
    () => true,
  );
  return report.kind === "dure.sessions.list" && report.aliveComplete === true ? report.sessions : null;
}

/** The agents among `sessions` that run. One whose state can't be told counts
 * as running. */
export const runningAmong = (sessions) =>
  sessions.filter(({ liveness, provider }) => liveness.state !== "exited" && provider.id !== "local-shell");

/** The schedules that would no longer run; null when they can't be read. */
async function activeSchedules({ profile, request: requestBackend }) {
  const report = await collectScheduleCommand({
    action: "list",
    backend: { profile },
    requestBackend,
    deadlineMs: REQUEST_DEADLINE_MS,
  });
  if (!Array.isArray(report.schedules) || report.complete !== true) return null;
  return report.schedules.filter(({ enabled }) => enabled).map(({ scheduleId }) => shown(scheduleId));
}

/** `key`'s list from the phone hub's `operation`, as `pick` reads each entry:
 * empty where the backend has no hub, or one that was never set up, and null
 * when it can't be read. */
async function hubList({ profile, request }, operation, key, pick) {
  if (!profile.expected.capabilities.includes(PHONE_HUB_CAPABILITY)) return [];
  try {
    const { result } = await request(
      profile,
      { operation, body: { schemaVersion: 1 }, requiredCapabilities: [PHONE_HUB_CAPABILITY] },
      { deadlineMs: REQUEST_DEADLINE_MS },
    );
    const listed = result?.[key];
    return Array.isArray(listed) ? listed.map(pick) : null;
  } catch (error) {
    return refusalCode(error) === "phone_hub_identity_absent" ? [] : null;
  }
}

/** Whether the hub there can be turned off and tell its phones: true where
 * there is none, or one that was never set up, and null when it can't be told. */
async function hubTurnsOff({ profile, request }) {
  if (!profile.expected.capabilities.includes(PHONE_HUB_CAPABILITY)) return true;
  try {
    const { result } = await request(
      profile,
      { operation: "phone_hub.status", body: { schemaVersion: 1 }, requiredCapabilities: [PHONE_HUB_CAPABILITY] },
      { deadlineMs: REQUEST_DEADLINE_MS },
    );
    return Array.isArray(result?.features) && result.features.includes(HUB_OFF_FEATURE);
  } catch (error) {
    return refusalCode(error) === "phone_hub_identity_absent" ? true : null;
  }
}

/** What would stop with the backend at `profile`: every session, and its
 * schedules, phones and teams by name. `hubOff` says whether its phone hub can
 * be turned off. */
export async function whatStops(backend) {
  const [sessions, schedules, phones, teams, hubOff] = await Promise.all([
    sessionsThere(backend),
    activeSchedules(backend),
    hubList(backend, "phone_hub.devices", "devices", (device) => shown(device?.label)),
    hubList(backend, "phone_hub.team_list", "organizations", (team) => shown(team?.name)),
    hubTurnsOff(backend),
  ]);
  return { sessions, schedules, phones: hubOff === null ? null : phones, teams, hubOff };
}

/** The schedules, phones and teams a person was shown, in short: the server
 * compares it with what is there when the removal begins. */
export const stopsDigest = ({ schedules, phones, teams }) =>
  createHash("sha256")
    .update(JSON.stringify([schedules, phones, teams].map((list) => list && [...list].sort())))
    .digest("hex")
    .slice(0, 32);
