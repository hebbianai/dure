// What a QA run started in a disposable root, and how it stops all of it and
// nothing else. On Linux its processes are found by an environment value only
// they carry, such as the root's HOME or HMUX_DISCOVERY_ROOT, never by name or
// a shared pattern. The backend also leaves an alias under /tmp/d.<uid> that
// points into the root.
import fs from "node:fs";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";

/** Whether process `pid` carries one of `marks` (`NAME=value`) in its environment. */
export function carries(pid, marks) {
  let variables;
  try {
    variables = fs.readFileSync(`/proc/${pid}/environ`, "utf8").split("\0");
  } catch {
    return false;
  }
  return marks.some((mark) => variables.includes(mark));
}

/** The processes, this one aside, that carry one of `marks`; none where there is no /proc. */
export function processesCarrying(marks) {
  let entries = [];
  try {
    entries = fs.readdirSync("/proc");
  } catch {
    return [];
  }
  return entries.filter((entry) => /^\d+$/u.test(entry) && Number(entry) !== process.pid && carries(entry, marks)).map(Number);
}

/** Removes the backend's aliases in `aliases` that point into `root`. */
export function removeBackendAliases(root, aliases = path.join("/tmp", `d.${process.getuid?.() ?? "owner"}`)) {
  let names = [];
  try {
    names = fs.readdirSync(aliases);
  } catch {
    return;
  }
  for (const name of names) {
    const alias = path.join(aliases, name);
    try {
      if (fs.lstatSync(alias).isSymbolicLink() && fs.readlinkSync(alias).startsWith(`${root}${path.sep}`)) fs.unlinkSync(alias);
    } catch {
      // Gone meanwhile.
    }
  }
}

/** Stops what the disposable `root` started: the backend `dureHome` records,
 * when it carries one of `marks`, then every process that does, TERM before
 * KILL, and then the backend's alias into `root`. */
export async function stopDisposableRoot({ root, dureHome, marks, settleMs = 2000 }) {
  try {
    const record = JSON.parse(fs.readFileSync(path.join(dureHome, "backend", "control-plane.json"), "utf8"));
    if (Number.isSafeInteger(record.processId) && carries(record.processId, marks)) process.kill(record.processId, "SIGTERM");
  } catch {
    // No backend record: nothing started one, or it is already gone.
  }
  await delay(settleMs);
  for (const signal of ["SIGTERM", "SIGKILL"]) {
    for (const pid of processesCarrying(marks)) {
      try {
        process.kill(pid, signal);
      } catch {
        // It exited.
      }
    }
    await delay(settleMs / 2);
  }
  removeBackendAliases(root);
}
