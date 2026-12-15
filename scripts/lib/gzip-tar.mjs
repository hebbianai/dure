// A gzip tar of one directory, written without a tar executable, so every
// build host writes the same layout from the same tree: entries in name order
// below the directory's own name, links stored as links, owner root (0:0),
// the modes the caller gives and each entry's own modification time. Plain
// ustar headers only: a path ustar can't hold is refused rather than written
// in an extension some host's tar may not read.
import fs from "node:fs";
import path from "node:path";
import { Readable } from "node:stream";
import { pipeline } from "node:stream/promises";
import zlib from "node:zlib";

const BLOCK = 512;
/** Tar writers pad the archive to whole records of 20 blocks. */
const RECORD = 20 * BLOCK;
const NAME_BYTES = 100;
const PREFIX_BYTES = 155;
const TYPES = Object.freeze({ file: "0", link: "2", directory: "5" });

const bytes = (text) => Buffer.byteLength(text, "utf8");

/** ustar keeps a long path as a prefix and a name, split at a slash. */
function splitPath(entry) {
  if (bytes(entry) <= NAME_BYTES) return { prefix: "", name: entry };
  for (let slash = entry.indexOf("/"); slash > 0; slash = entry.indexOf("/", slash + 1)) {
    const prefix = entry.slice(0, slash);
    const name = entry.slice(slash + 1);
    if (bytes(prefix) <= PREFIX_BYTES && name !== "" && bytes(name) <= NAME_BYTES) return { prefix, name };
  }
  throw new Error(`tar_path_too_long: ${entry}`);
}

function text(block, offset, width, value) {
  if (bytes(value) > width) throw new Error(`tar_field_too_long: ${value}`);
  block.write(value, offset, width, "utf8");
}

/** A numeric field: zero-padded octal and a terminating NUL. */
function octal(block, offset, width, value) {
  const digits = value.toString(8);
  if (!Number.isSafeInteger(value) || value < 0 || digits.length > width - 1) {
    throw new Error(`tar_number_out_of_range: ${value}`);
  }
  block.write(`${digits.padStart(width - 1, "0")}\0`, offset, width, "latin1");
}

/** One entry's 512-byte ustar header. */
function ustarHeader({ entry, type, mode, size = 0, mtime, linkname = "" }) {
  const block = Buffer.alloc(BLOCK);
  const { prefix, name } = splitPath(entry);
  text(block, 0, NAME_BYTES, name);
  octal(block, 100, 8, mode);
  octal(block, 108, 8, 0);
  octal(block, 116, 8, 0);
  octal(block, 124, 12, size);
  octal(block, 136, 12, mtime);
  // The checksum counts its own field as spaces.
  block.fill(0x20, 148, 156);
  block.write(TYPES[type], 156, 1, "latin1");
  text(block, 157, NAME_BYTES, linkname);
  block.write("ustar\u000000", 257, 8, "latin1");
  text(block, 265, 32, "root");
  text(block, 297, 32, "root");
  octal(block, 329, 8, 0);
  octal(block, 337, 8, 0);
  text(block, 345, PREFIX_BYTES, prefix);
  const sum = block.reduce((total, byte) => total + byte, 0);
  block.write(`${sum.toString(8).padStart(6, "0")}\0 `, 148, 8, "latin1");
  return block;
}

/** `root/name` and everything below it, parents first, children by name,
 * without following links. */
function* entries(root, name) {
  const file = path.join(root, name);
  const stat = fs.lstatSync(file);
  yield { entry: name, file, stat };
  if (stat.isDirectory()) {
    for (const child of fs.readdirSync(file).sort()) yield* entries(root, `${name}/${child}`);
  }
}

async function* tarBytes(root, name, mode) {
  let written = 0;
  const emit = (chunk) => {
    written += chunk.length;
    return chunk;
  };
  for (const { entry, file, stat } of entries(root, name)) {
    const mtime = Math.floor(stat.mtimeMs / 1000);
    if (stat.isSymbolicLink()) {
      yield emit(ustarHeader({ entry, type: "link", mode: 0o777, mtime, linkname: fs.readlinkSync(file) }));
    } else if (stat.isDirectory()) {
      yield emit(ustarHeader({ entry: `${entry}/`, type: "directory", mode: mode(stat), mtime }));
    } else if (stat.isFile()) {
      yield emit(ustarHeader({ entry, type: "file", mode: mode(stat), size: stat.size, mtime }));
      let read = 0;
      for await (const chunk of fs.createReadStream(file)) {
        read += chunk.length;
        yield emit(chunk);
      }
      if (read !== stat.size) throw new Error(`tar_file_changed: ${entry}`);
      const padding = (BLOCK - (stat.size % BLOCK)) % BLOCK;
      if (padding) yield emit(Buffer.alloc(padding));
    } else {
      throw new Error(`tar_file_type_unsupported: ${entry}`);
    }
  }
  // Two zero blocks end the archive; the last record is filled with zeros.
  const end = written + 2 * BLOCK;
  yield Buffer.alloc(2 * BLOCK + ((RECORD - (end % RECORD)) % RECORD));
}

/**
 * Write `directory/name` and everything below it to a new gzip tar at
 * `output`, its entries named from `name`. `mode(stat)` gives each directory's
 * and file's mode; links keep theirs. A failure leaves no partial archive.
 */
export async function writeGzipTar({ directory, name, output, mode }) {
  const fd = fs.openSync(output, "wx", 0o644);
  try {
    await pipeline(
      Readable.from(tarBytes(directory, name, mode)),
      zlib.createGzip(),
      fs.createWriteStream(null, { fd }),
    );
  } catch (error) {
    fs.rmSync(output, { force: true });
    throw error;
  }
  return output;
}
