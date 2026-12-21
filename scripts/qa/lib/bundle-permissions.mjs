import fs from "node:fs";
import path from "node:path";

/** Ensure newly created QA files and directories are not writable by group or others. */
export function restrictQaUmask() {
  if (process.platform === "win32") return;
  process.umask(0o022);
}

/** Recursively clear group and other write bits under a QA bundle directory.
 * Symlinks are left untouched so targets outside the bundle are never altered. */
export function normalizeBundlePermissions(rootDirectory) {
  if (process.platform === "win32") return;
  const pending = [path.resolve(rootDirectory)];
  while (pending.length > 0) {
    const current = pending.pop();
    const stats = fs.lstatSync(current);
    if (stats.isSymbolicLink()) continue;
    const mode = stats.mode & 0o7777;
    if ((mode & 0o022) !== 0) {
      fs.chmodSync(current, mode & ~0o022);
    }
    if (stats.isDirectory()) {
      for (const entry of fs.readdirSync(current)) {
        pending.push(path.join(current, entry));
      }
    }
  }
}
