import { closeSync, constants, fsyncSync, openSync, realpathSync } from "node:fs";

/** Windows' JavaScript realpath preserves the caller's spelling. */
export function realPath(path) {
  if (process.platform !== "win32") return realpathSync(path);
  return realpathSync.native(path).replace(/^\\\\\?\\UNC\\/i, "\\\\").replace(/^\\\\\?\\/, "");
}

// Node's Windows stat has synthetic Unix modes and uids and cannot inspect
// ACLs. The backend checks those, including the home and its own folders.
// lstat still identifies links and junctions, and a file must have one name.
export function ownerOnly(stat, platform = process.platform, uid = process.getuid?.()) {
  if (platform === "win32") return !stat.isSymbolicLink() && (!stat.isFile() || Number(stat.nlink) === 1);
  return (Number(stat.mode) & 0o077) === 0 && (uid === undefined || BigInt(stat.uid) === BigInt(uid));
}

export function ownerDirectory(stat, platform = process.platform) {
  return stat.isDirectory() && !stat.isSymbolicLink() && ownerOnly(stat, platform);
}

/** Bundled programs are allowed to be readable by other accounts. */
export function regularProgram(stat, platform = process.platform) {
  return stat.isFile() && (platform === "win32" ? ownerOnly(stat, platform) : (Number(stat.mode) & 0o111) !== 0);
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

/** A scanner or reader on Windows may briefly hold a file without delete sharing. */
export function retryOwnerWrite(operation, platform = process.platform) {
  for (let delay = 5; ; delay *= 2) {
    try {
      return operation();
    } catch (error) {
      if (platform !== "win32" || delay > 80 || !["EPERM", "EACCES", "EBUSY"].includes(error?.code)) throw error;
      Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, delay);
    }
  }
}
