// Reads the small owner-only JSON records Dure processes leave about their own
// runs, and the fields those records share.

import { ownerOnly } from "./owner-file.mjs";
import { lstatSync, readFileSync } from "node:fs";

const MAX_RECORD_BYTES = 16 * 1024;
/** The latest time a `Date` can hold. */
const MAX_TIME_MS = 8.64e15;

export function readOwnerJson(pathname) {
  try {
    const stat = lstatSync(pathname);
    if (
      !stat.isFile() ||
      stat.size > MAX_RECORD_BYTES ||
      !ownerOnly(stat)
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
