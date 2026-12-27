import { randomBytes } from "node:crypto";
import fs from "node:fs";
import { homedir } from "node:os";
import path from "node:path";
import { ownerDirectory, ownerOnly, retryOwnerWrite } from "./owner-file.mjs";
import { environmentValue } from "./program-launch.mjs";
import { ensureAppRoot } from "./app-control-location.mjs";

// Small JSON caches under <DURE_HOME>/cache/<namespace>. They only save work:
// an entry that is missing, not the user's own, oversized or unreadable is a
// miss, and a write replaces the entry atomically or not at all.

function dureHome(environment) {
  const root = environmentValue(environment, "DURE_HOME");
  return root
    ? path.resolve(root)
    : path.join(homedir(), ".dure");
}

/** The cache file `name` in `namespace`; both must be single path segments. */
export function dureCacheFile(environment, namespace, name) {
  return path.join(dureHome(environment), "cache", namespace, `${name}.json`);
}

function ensureOwnerDirectories(directory) {
  const cacheRoot = path.dirname(directory);
  ensureAppRoot(path.dirname(cacheRoot));
  for (const candidate of [path.dirname(cacheRoot), cacheRoot, directory]) {
    try {
      fs.mkdirSync(candidate, { mode: 0o700 });
    } catch (error) {
      if (error?.code !== "EEXIST") throw error;
    }
    const stat = fs.lstatSync(candidate);
    if (!ownerDirectory(stat)) {
      throw new Error("Dure cache directory is unsafe");
    }
  }
}

export function readOwnerCacheJson(pathname, maximumBytes) {
  try {
    const stat = fs.lstatSync(pathname);
    if (stat.isSymbolicLink() || !stat.isFile() || stat.size > maximumBytes || !ownerOnly(stat)) {
      return null;
    }
    return JSON.parse(fs.readFileSync(pathname, "utf8"));
  } catch {
    return null;
  }
}

/** Throws when the cache directory is unsafe; skips a value over the bound. */
export function writeOwnerCacheJson(pathname, value, maximumBytes) {
  const directory = path.dirname(pathname);
  ensureOwnerDirectories(directory);
  const source = `${JSON.stringify(value)}\n`;
  if (Buffer.byteLength(source) > maximumBytes) return;
  const temporary = path.join(
    directory,
    `.${path.basename(pathname)}.${process.pid}.${randomBytes(8).toString("hex")}`,
  );
  let descriptor;
  try {
    descriptor = fs.openSync(temporary, "wx", 0o600);
    fs.writeFileSync(descriptor, source, "utf8");
    fs.fsyncSync(descriptor);
    fs.closeSync(descriptor);
    descriptor = undefined;
    retryOwnerWrite(() => fs.renameSync(temporary, pathname));
  } finally {
    if (descriptor !== undefined) fs.closeSync(descriptor);
    try {
      retryOwnerWrite(() => fs.unlinkSync(temporary));
    } catch (error) {
      if (error?.code !== "ENOENT") throw error;
    }
  }
}

/** After a successful write, retire only matching private entries in that
 * namespace. Concurrent cleanup or a failed unlink cannot undo the write. */
export function pruneOwnerCacheFiles(written, matches, beforeMs) {
  const directory = path.dirname(written);
  let names;
  try {
    names = fs.readdirSync(directory);
  } catch {
    return;
  }
  for (const name of names) {
    if (!matches(name)) continue;
    const file = path.join(directory, name);
    try {
      const stat = fs.lstatSync(file);
      if (stat.isFile() && ownerOnly(stat) && stat.mtimeMs < beforeMs) retryOwnerWrite(() => fs.unlinkSync(file));
    } catch {
      // Another writer may have removed this entry already.
    }
  }
}
