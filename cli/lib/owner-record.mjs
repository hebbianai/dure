// Reads the small owner-only JSON records Dure processes leave about their own
// runs, and the fields those records share.

import { lstatSync, readFileSync } from "node:fs";

const MAX_RECORD_BYTES = 16 * 1024;
/** The latest time a `Date` can hold. */
const MAX_TIME_MS = 8.64e15;

/** Windows has no mode bits for other users; Node reports every file there as open to all. */
function readableByOthers(stat) {
  return process.platform !== "win32" && (stat.mode & 0o077) !== 0;
}

export function readOwnerJson(pathname) {
  try {
    const stat = lstatSync(pathname);
    if (
      !stat.isFile() ||
      stat.size > MAX_RECORD_BYTES ||
      readableByOthers(stat) ||
      (typeof process.getuid === "function" && stat.uid !== process.getuid())
    ) {
      return null;
    }
    return JSON.parse(readFileSync(pathname, "utf8"));
  } catch {
    return null;
  }
}

export function text(value, maximum = 512) {
  return typeof value === "string" && value.length > 0
    ? value.slice(0, maximum).replace(/[\u0000-\u001f\u007f]/g, " ")
    : null;
}

export function time(value) {
  return Number.isSafeInteger(value) && value >= 0 && value <= MAX_TIME_MS ? value : null;
}

export function processId(value) {
  return Number.isSafeInteger(value) && value > 0 ? value : null;
}

export function iso(milliseconds) {
  return new Date(milliseconds).toISOString();
}
