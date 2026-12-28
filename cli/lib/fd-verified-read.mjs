import { closeSync, constants, fstatSync, lstatSync, openSync, readdirSync, readSync, unlinkSync } from "node:fs";
import { join } from "node:path";
import { ownerOnly, retryWhileHeld } from "./owner-file.mjs";

/** Read one bounded record. On Windows, where O_NOFOLLOW is absent, always
 * compare the directory entry with the open file before and after reading.
 * Catalogs also require those comparisons on Unix. */
export function readVerifiedOwnerBytes(path, maximum, {
  platform = process.platform, noFollow, refuse, attempts = 1, staging,
}) {
  const windows = platform === "win32";
  const checkPath = windows || !!noFollow;
  const same = (a, b) => a.dev === b.dev && a.ino === b.ino && a.size === b.size &&
    a.mtimeNs === b.mtimeNs && a.ctimeNs === b.ctimeNs && (!windows || a.nlink === b.nlink);
  function safe(stat) {
    // A publisher links the finished file before removing its staging name.
    if (windows && stat.nlink === 2n) return false;
    if (!stat.isFile() || stat.isSymbolicLink() || stat.size < 1n || !ownerOnly(stat, platform)) refuse("unsafe");
    if (stat.size > BigInt(maximum)) refuse("too_large");
    return true;
  }

  function open() {
    const flag = noFollow ? noFollow() : windows ? 0 : constants.O_NOFOLLOW ?? 0;
    return openSync(path, constants.O_RDONLY | flag | (constants.O_CLOEXEC ?? 0));
  }

  let linked;
  function readOnce() {
    linked = undefined;
    const entry = checkPath && lstatSync(path, { bigint: true });
    if (entry && !safe(entry)) {
      linked = entry;
      return null;
    }
    const fd = open();
    try {
      const before = fstatSync(fd, { bigint: true });
      if (!safe(before) || (entry && !same(entry, before))) return null;
      const bytes = readVerifiedDescriptorBytes(fd, before);
      if (checkPath) {
        const after = lstatSync(path, { bigint: true, throwIfNoEntry: false });
        if (!after || !same(before, after) || (windows && !ownerOnly(after, platform))) return null;
      }
      return bytes;
    } finally {
      closeSync(fd);
    }
  }

  for (let attempt = 1; ; attempt++) {
    const bytes = retryWhileHeld(readOnce, platform);
    if (bytes) return bytes;
    if (attempt >= (windows ? 6 : attempts)) break;
    if (windows) Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 10 * 2 ** (attempt - 1));
  }
  if (windows && linked && staging && removeStagingLink()) {
    const bytes = readOnce();
    if (bytes) return bytes;
  }
  refuse("changed");

  // Keep the refused file open through unlink. A failed check or a racing
  // reader leaves the original refusal in place. Never retry the cleanup.
  function removeStagingLink() {
    if (!linked.isFile() || linked.isSymbolicLink() || linked.size < 1n || linked.size > BigInt(maximum)) return false;
    if (BigInt(Date.now()) * 1_000_000n - linked.mtimeNs <= 60_000_000_000n) return false;
    const matches = (stat) => stat?.isFile() && !stat.isSymbolicLink() && same(linked, stat);
    const inspect = (name) => lstatSync(name, { bigint: true, throwIfNoEntry: false });
    let fd;
    try {
      fd = open();
      const opened = fstatSync(fd, { bigint: true });
      if (!matches(opened)) return false;
      for (const name of readdirSync(staging.folder)) {
        if (!staging.matches(name)) continue;
        const staged = join(staging.folder, name);
        if (!matches(inspect(staged))) continue;
        // The Windows owner check starts PowerShell. Recheck both names after it returns.
        if (!staging.ownsEntry(path, opened)) return false;
        if (!matches(inspect(path)) || !matches(inspect(staged))) return false;
        unlinkSync(staged);
        return true;
      }
    } catch {
      return false;
    } finally {
      if (fd !== undefined) closeSync(fd);
    }
    return false;
  }
}

/** Read through the same descriptor the caller validated for type, size
 * and ownership with fstatSync({ bigint: true }). Read one extra byte to
 * detect growth. A changed identity, timestamp or byte count returns null,
 * never partial content. I/O errors propagate. */
export function readVerifiedDescriptorText(descriptor, before) {
  return readVerifiedDescriptorBytes(descriptor, before)?.toString("utf8") ?? null;
}

/** The same verified read for binary records and strict UTF-8 decoders. */
function readVerifiedDescriptorBytes(descriptor, before) {
  const buffer = Buffer.alloc(Number(before.size) + 1);
  let offset = 0;
  while (offset < buffer.length) {
    const count = readSync(
      descriptor,
      buffer,
      offset,
      buffer.length - offset,
      null,
    );
    if (count === 0) break;
    offset += count;
  }
  if (!unchangedSince(descriptor, before, offset)) return null;
  return buffer.subarray(0, offset);
}

const LINE_CHUNK_BYTES = 64 * 1024;

/** The same identity check for positional reads. Pass null for an overlong
 * line. Returning false stops the scan. Discard all lines on a null result. */
export function readVerifiedDescriptorLines(descriptor, before, onLine, { maxLineBytes }) {
  const chunk = Buffer.alloc(LINE_CHUNK_BYTES);
  const expected = Number(before.size);
  let position = 0;
  let parts = [];
  let lineBytes = 0;
  let overlong = false;
  const endLine = () => {
    const text = overlong ? null : Buffer.concat(parts, lineBytes).toString("utf8");
    parts = [];
    lineBytes = 0;
    overlong = false;
    return onLine(text) !== false;
  };
  for (;;) {
    // Positional reads leave the descriptor's own offset where it was.
    const count = readSync(descriptor, chunk, 0, chunk.length, position);
    if (count === 0) break;
    position += count;
    if (position > expected) return null;
    const view = chunk.subarray(0, count);
    let start = 0;
    while (start <= count) {
      const newline = view.indexOf(0x0a, start);
      const stop = newline === -1 ? count : newline;
      if (!overlong) {
        if (lineBytes + (stop - start) > maxLineBytes) {
          overlong = true;
          parts = [];
          lineBytes = 0;
        } else if (stop > start) {
          parts.push(Buffer.from(view.subarray(start, stop)));
          lineBytes += stop - start;
        }
      }
      if (newline === -1) break;
      if (!endLine()) return "stopped";
      start = newline + 1;
    }
  }
  if ((lineBytes > 0 || overlong) && !endLine()) return "stopped";
  return unchangedSince(descriptor, before, position) ? "read" : null;
}

/** Whether the descriptor still names the file `before` saw, and `bytesRead`
 * of it were read. */
function unchangedSince(descriptor, before, bytesRead) {
  const after = fstatSync(descriptor, { bigint: true });
  return (
    bytesRead === Number(before.size) &&
    after.dev === before.dev &&
    after.ino === before.ino &&
    after.size === before.size &&
    after.mtimeNs === before.mtimeNs &&
    after.ctimeNs === before.ctimeNs
  );
}
