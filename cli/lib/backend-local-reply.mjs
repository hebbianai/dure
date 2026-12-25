import { createConnection } from "node:net";

// Keep ordinary replies incremental. For a reply the caller must clear,
// read into one allocation, plus a byte to detect a reply over the limit.
export function localReply(limit, clearResponse, tooLarge) {
  const bytes = clearResponse ? Buffer.alloc(limit + 1) : undefined;
  const chunks = [];
  let used = 0;
  function accept(count) {
    if (count > limit - used) {
      tooLarge();
      return false;
    }
    used += count;
    return true;
  }
  return {
    open(path, connect = createConnection) {
      if (bytes) {
        return connect({
          path,
          onread: { buffer: () => bytes.subarray(used), callback: accept },
        });
      }
      const socket = connect(path);
      socket.on("data", (chunk) => {
        const part = Buffer.from(chunk);
        if (accept(part.length)) chunks.push(part);
      });
      return socket;
    },
    finish(kind) {
      if (!bytes) return Buffer.concat(chunks);
      // On success the parser's caller owns this slice through its finally.
      if (kind === "success") return bytes.subarray(0, used);
      bytes.fill(0);
      return Buffer.alloc(0);
    },
  };
}
