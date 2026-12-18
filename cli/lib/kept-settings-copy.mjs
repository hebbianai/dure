// One dated copy of a person's settings file, kept beside it before Dure changes
// it for the first time, so that whatever a change gets wrong can be put back.
import { randomUUID } from "node:crypto";
import fs from "node:fs";
import path from "node:path";

/** What follows the file's own name in the copy's, before the date. */
export const SETTINGS_COPY = ".before-dure-";

/**
 * Keeps a copy of `filePath` as `<name>.before-dure-<date>` and says where it
 * is, unless one is there already: a later one would hold what Dure had made of
 * the file. Only its owner can read it.
 */
export function keepSettingsCopy(filePath) {
  const content = fs.readFileSync(filePath);
  if (content.length === 0) return;
  const folder = path.dirname(filePath);
  const prefix = `${path.basename(filePath)}${SETTINGS_COPY}`;
  if (fs.readdirSync(folder).some((name) => name.startsWith(prefix))) return;
  const copy = path.join(folder, `${prefix}${new Date().toISOString().slice(0, 10)}`);
  const unfinished = path.join(folder, `.${path.basename(copy)}.next-${process.pid}-${randomUUID()}`);
  try {
    const descriptor = fs.openSync(unfinished, "wx", 0o600);
    try {
      fs.writeFileSync(descriptor, content);
      fs.fsyncSync(descriptor);
    } finally {
      fs.closeSync(descriptor);
    }
    fs.renameSync(unfinished, copy);
  } finally {
    fs.rmSync(unfinished, { force: true });
  }
  process.stderr.write(`Kept a copy of ${filePath} as it was: ${copy}\n`);
}
