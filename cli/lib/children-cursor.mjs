import { Buffer } from "node:buffer";
import { createHash } from "node:crypto";
import { lutimesSync } from "node:fs";
import { dureCacheFile, pruneOwnerCacheFiles, readOwnerCacheJson, writeOwnerCacheJson } from "./owner-cache-file.mjs";
import { boundedString } from "./session-runtime-projection.mjs";

const CURSOR_PREFIX = "c1.";
const MAX_CURSOR_LENGTH = 65536;
// The outcomes kept per child: a finished turn and the waits after it.
export const KEPT_OUTCOMES = 4;

const SNAPSHOT_IDLE_MS = 7 * 24 * 60 * 60 * 1000;
const isSnapshot = (name) => /^[0-9a-f]{64}\.json$/u.test(name);
const INLINE_LIMIT = 256;
const MAX_SNAPSHOT_BYTES = 16 * 1024 * 1024;
const snapshotFile = (environment, id) => dureCacheFile(environment, "children-wait", id);
const snapshotId = (json) => createHash("sha256").update(json).digest("hex");

function readSnapshot(file, id) {
  const value = readOwnerCacheJson(file, MAX_SNAPSHOT_BYTES);
  if (!value || snapshotId(JSON.stringify(value)) !== id) return null;
  const now = new Date();
  try {
    lutimesSync(file, now, now);
  } catch {
    // A read-only cache can still resume a valid cursor.
  }
  return value;
}

function checkedMarks(marks) {
  if (marks === null || typeof marks !== "object" || Array.isArray(marks)) return null;
  const entries = Object.entries(marks);
  return entries.every(([operationId, known]) => boundedString(operationId) && Array.isArray(known) &&
      known.length > 0 && known.length <= KEPT_OUTCOMES && known.every((mark) => boundedString(mark)))
    ? new Map(entries)
    : null;
}

/** Inline small waits and keep larger histories by content. Concurrent waits
 * can resume independently, and an unchanged observation reuses its file. */
export function encodeChildrenCursor(marks, environment) {
  const value = Object.fromEntries(marks);
  const json = JSON.stringify(value);
  const bytes = Buffer.byteLength(json);
  if (bytes > INLINE_LIMIT && bytes < MAX_SNAPSHOT_BYTES) {
    const id = snapshotId(json);
    const file = snapshotFile(environment, id);
    try {
      if (!readSnapshot(file, id)) {
        writeOwnerCacheJson(file, value, MAX_SNAPSHOT_BYTES);
        pruneOwnerCacheFiles(file, isSnapshot, Date.now() - SNAPSHOT_IDLE_MS);
      }
      return "c2." + id;
    } catch {
      // A read-only home can still use the original self-contained format.
    }
  }
  if (CURSOR_PREFIX.length + Math.ceil(bytes * 4 / 3) > MAX_CURSOR_LENGTH) return null;
  return CURSOR_PREFIX + Buffer.from(json).toString("base64url");
}

/** Validate the token before resolving the command's Dure home. */
export function parseChildrenCursor(text) {
  if (typeof text !== "string" || text.length > MAX_CURSOR_LENGTH) return null;
  if (/^c2\.[0-9a-f]{64}$/u.test(text)) return text.slice(3);
  if (!text.startsWith(CURSOR_PREFIX)) return null;
  try {
    return checkedMarks(JSON.parse(Buffer.from(text.slice(CURSOR_PREFIX.length), "base64url").toString("utf8")));
  } catch {
    return null;
  }
}

export function resolveChildrenCursor(after, environment) {
  if (typeof after !== "string") return after;
  const marks = checkedMarks(readSnapshot(snapshotFile(environment, after), after));
  if (!marks) {
    throw Object.assign(new Error("Cannot read the --after cursor. Use the same Dure home or start a new wait without --after."), {
      code: "wait_cursor_unavailable",
    });
  }
  return marks;
}
