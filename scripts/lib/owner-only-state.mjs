import { lstatSync, mkdirSync } from "node:fs";

/** Host-wide state that one account's processes share (build storage
 * reservations, the release host lease) lives in directories and files only
 * that account can read or replace, and never behind a link. */

export function safeLstat(pathname) {
  try {
    return lstatSync(pathname);
  } catch (error) {
    if (error?.code === "ENOENT") return null;
    throw error;
  }
}

function ownerOnly(stat) {
  const owned = typeof process.getuid !== "function" || stat.uid === process.getuid();
  return owned && (process.platform === "win32" || (stat.mode & 0o077) === 0);
}

/** Create the directory owner-only when asked, then require it to be one. */
export function assertOwnerOnlyDirectory(pathname, { description, create = true }) {
  if (create) mkdirSync(pathname, { recursive: true, mode: 0o700 });
  const stat = safeLstat(pathname);
  if (!stat?.isDirectory() || stat.isSymbolicLink() || !ownerOnly(stat)) {
    throw new Error(`${description} directory is unsafe: ${pathname}`);
  }
}

/** The stat of an owner-only regular file of at most maxBytes. */
export function ownerOnlyFileStat(pathname, { description, maxBytes }) {
  const stat = lstatSync(pathname);
  if (!stat.isFile() || stat.isSymbolicLink() || !ownerOnly(stat) || stat.size > maxBytes) {
    throw new Error(`${description} file is unsafe: ${pathname}`);
  }
  return stat;
}
