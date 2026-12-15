import { fstatSync, readSync } from "node:fs";

/**
 * Read the full contents of an already-open file descriptor and re-verify the
 * file's identity afterwards.
 *
 * TOCTOU contract: `before` must be the `fstatSync(descriptor, { bigint: true })`
 * snapshot the caller already validated (file type, size bounds, ownership)
 * on this exact descriptor — validation and read share one open descriptor,
 * so a path swap after the caller's checks cannot redirect the read. The read
 * is bounded by that snapshot: the buffer is one byte larger than
 * `before.size` so a concurrently grown file overshoots the expected byte
 * count instead of silently truncating. After the read, the descriptor is
 * fstat-ed again and `dev`/`ino`/`size`/`mtimeNs`/`ctimeNs` must all be
 * unchanged and the bytes read must equal `before.size`; otherwise the
 * content was mutated mid-read and is rejected.
 *
 * Returns the UTF-8 text on success, or `null` when the identity re-check
 * fails. Callers must treat `null` as a concurrent-change failure, never as
 * content. I/O errors from read/fstat propagate to the caller unchanged.
 */
export function readVerifiedDescriptorText(descriptor, before) {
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
  return buffer.subarray(0, offset).toString("utf8");
}

const LINE_CHUNK_BYTES = 64 * 1024;

/**
 * Read an already-open descriptor line by line, under the same TOCTOU
 * contract as `readVerifiedDescriptorText`: `before` is the caller's
 * validated snapshot, and the file's identity is checked again at the end.
 * Only the current line is held. `onLine` receives each line's UTF-8 text
 * without its newline, or `null` for a line longer than `maxLineBytes`,
 * which is skipped. It may return `false` to stop early.
 *
 * Returns `"read"` when every line was read and the identity still holds,
 * `"stopped"` when `onLine` stopped it, or `null` when the content changed
 * while it was read: the caller must then discard what `onLine` saw. I/O
 * errors propagate to the caller unchanged.
 */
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
