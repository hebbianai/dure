import { closeSync, constants, fsyncSync, openSync, realpathSync } from "node:fs";

/** Windows' JavaScript realpath preserves the caller's spelling. */
export function realPath(path) {
  if (process.platform !== "win32") return realpathSync(path);
  return realpathSync.native(path).replace(/^\\\\\?\\UNC\\/i, "\\\\").replace(/^\\\\\?\\/, "");
}

// Node's Windows stat has synthetic Unix modes and uids and cannot inspect
// access lists, so there this proves only that nothing is a link and that a
// file has one name. Who may write is decided by the person's profile, where
// the home is, and by the backend, which refuses a home that others can change;
// this CLI reads its records before that. The gateway checks who owns the pipe.
export function ownerOnly(stat, platform = process.platform, uid = process.getuid?.()) {
  if (platform === "win32") return !stat.isSymbolicLink() && (!stat.isFile() || Number(stat.nlink) === 1);
  return (Number(stat.mode) & 0o077) === 0 && (uid === undefined || BigInt(stat.uid) === BigInt(uid));
}

export function ownerDirectory(stat, platform = process.platform) {
  return stat.isDirectory() && !stat.isSymbolicLink() && ownerOnly(stat, platform);
}

/** Bundled programs are allowed to be readable by other accounts, and to have
 * another name, as one that Cargo built has. */
export function regularProgram(stat, platform = process.platform) {
  return stat.isFile() && (platform === "win32" || (Number(stat.mode) & 0o111) !== 0);
}

export function writableByOthers(stat, platform = process.platform) {
  return platform !== "win32" && (Number(stat.mode) & 0o022) !== 0;
}

export function syncDirectory(path, platform = process.platform) {
  // Node cannot open a directory for fsync on Windows. Files are still flushed.
  if (platform === "win32") return;
  const directory = openSync(path, constants.O_RDONLY | (constants.O_CLOEXEC ?? 0));
  try {
    fsyncSync(directory);
  } finally {
    closeSync(directory);
  }
}

/** Another program on Windows, such as a scanner or one replacing the file, may
 * briefly hold a file so that it can be neither read nor replaced. */
export function retryWhileHeld(operation, platform = process.platform) {
  for (let delay = 5; ; delay *= 2) {
    try {
      return operation();
    } catch (error) {
      if (platform !== "win32" || delay > 80 || !["EPERM", "EACCES", "EBUSY"].includes(error?.code)) throw error;
      Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, delay);
    }
  }
}
