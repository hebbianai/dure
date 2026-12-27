// Reads the refusals a backend writes down because no other record holds them
// (refusal_record.rs, #2891): a start that a check stopped before its first stage.
import { createHash } from "node:crypto";
import { dirname, join } from "node:path";
import { readOwnerFile } from "./owner-file-read.mjs";

/** Twice what one backend keeps: two can add a line while one replaces the other. */
const MAX_BYTES = 512 * 1024;
const CODE = /^[a-z0-9_]{1,128}$/u;
const RELEASE = /^\d{1,6}\.\d{1,6}\.\d{1,6}$/u;
const ASKED_BY = ["person", "agent"];

/** The link a refusal has to the start with this request key. */
export function refusalLink(key) {
  return createHash("sha256").update(`dure.refusal.v1\0${key}`).digest("hex").slice(0, 32);
}

function readLine(line) {
  try {
    const { at, release, operation, stage, reason, askedBy, link } = JSON.parse(line);
    if (operation !== "start" || !Number.isSafeInteger(at) || typeof link !== "string") return null;
    if (![stage, reason].every((code) => typeof code === "string" && CODE.test(code))) return null;
    return {
      at, link, stage, error_code: reason, kind: "stage_failed",
      release: typeof release === "string" && RELEASE.test(release) ? release : undefined,
      askedBy: ASKED_BY.includes(askedBy) ? askedBy : undefined,
    };
  } catch {
    return null;
  }
}

/** The refused starts since `sinceMs` by their link, each in the form of a journal's failed stage, and how many lines can't be read. */
export function readRefusedStarts(storePath, sinceMs) {
  const byLink = new Map();
  let text;
  try {
    text = readOwnerFile(join(dirname(storePath), "logs", "refusals.jsonl"), MAX_BYTES) ?? "";
  } catch {
    return { byLink, unreadable: 1 };
  }
  const read = text.split("\n").filter(Boolean).map(readLine);
  for (const refusal of read) {
    if (!refusal || refusal.at < sinceMs) continue;
    if (!byLink.has(refusal.link)) byLink.set(refusal.link, []);
    byLink.get(refusal.link).push(refusal);
  }
  return { byLink, unreadable: read.filter((refusal) => !refusal).length };
}
