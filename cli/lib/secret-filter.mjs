// Takes a value out of a command's output as it streams (#2843): what
// `dure secret run` gave a command must not come back to the agent through
// what the command printed.
//
// The value is found as it is, byte for byte, also when two writes split it.
// Only an ending that could begin it is held back, so a prompt without a
// line break still shows at once unless its last bytes begin the value. The
// filter knows nothing of encodings: a value printed in pieces, or encoded,
// passes (the docs say so). Each chunk it is given is zeroed once read.

/**
 * A filter for one stream.
 *
 * @param {Buffer} value what is taken out; at least one byte
 * @param {Buffer} shown what stands in its place
 * @returns {{ write(chunk: Buffer): Buffer, end(): Buffer }}
 */
export function secretFilter(value, shown) {
  if (value.length === 0) throw new RangeError("secretFilter needs a value");
  let held = Buffer.alloc(0);
  return {
    write(chunk) {
      const data = held.length === 0 ? chunk : Buffer.concat([held, chunk]);
      const parts = [];
      let from = 0;
      for (let at = data.indexOf(value, from); at !== -1; at = data.indexOf(value, from)) {
        parts.push(data.subarray(from, at), shown);
        from = at + value.length;
      }
      const keep = beginningAtEnd(data, from, value);
      parts.push(data.subarray(from, data.length - keep));
      const out = Buffer.concat(parts);
      const before = held;
      held = Buffer.from(data.subarray(data.length - keep));
      // What held the value is zeroed: the chunk as written, and the copy.
      data.fill(0);
      chunk.fill(0);
      before.fill(0);
      return out;
    },
    end() {
      const rest = held;
      held = Buffer.alloc(0);
      return rest;
    },
  };
}

/**
 * How many of the last bytes of `data`, after `from`, are the beginning of
 * `value` but not all of it.
 */
function beginningAtEnd(data, from, value) {
  const most = Math.min(value.length - 1, data.length - from);
  for (let at = data.length - most; at < data.length; at += 1) {
    at = data.indexOf(value[0], at);
    if (at === -1) return 0;
    const length = data.length - at;
    if (data.compare(value, 0, length, at, data.length) === 0) return length;
  }
  return 0;
}
