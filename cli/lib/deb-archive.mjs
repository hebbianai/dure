import fs from "node:fs";
import { gunzipSync } from "node:zlib";

// A Debian package is an `ar` archive: an 8-byte magic, then members, each a
// 60-byte header and its data padded to an even length. The installed files
// are in one `data.tar.*` member; `control.tar.*` describes the package.
const MAGIC = "!<arch>\n";
const HEADER_BYTES = 60;
const HEADER_END = "`\n";
const MAX_MEMBERS = 8;
const MAX_CONTROL_BYTES = 4 * 1024 * 1024;
const TAR_BLOCK = 512;

function parseMemberHeader(bytes) {
  const text = bytes.toString("latin1");
  const size = text.slice(48, 58).trim();
  if (text.slice(58, 60) !== HEADER_END || !/^\d{1,12}$/.test(size)) return null;
  return { name: text.slice(0, 16).trim().replace(/\/$/, ""), size: Number(size) };
}

function memberHeader(fd, offset) {
  const bytes = Buffer.alloc(HEADER_BYTES);
  if (fs.readSync(fd, bytes, 0, HEADER_BYTES, offset) !== HEADER_BYTES) return null;
  return parseMemberHeader(bytes);
}

/** The package's members, by name, with their byte ranges. */
function debMembers(fd) {
  const { size: fileSize } = fs.fstatSync(fd);
  const magic = Buffer.alloc(MAGIC.length);
  fs.readSync(fd, magic, 0, magic.length, 0);
  if (magic.toString("latin1") !== MAGIC) throw new Error("deb_archive_invalid");
  const members = new Map();
  let offset = MAGIC.length;
  while (offset < fileSize) {
    const member = memberHeader(fd, offset);
    const start = offset + HEADER_BYTES;
    if (member === null || start + member.size > fileSize || members.size === MAX_MEMBERS) {
      throw new Error("deb_archive_invalid");
    }
    members.set(member.name, { offset: start, size: member.size });
    offset = start + member.size + (member.size % 2);
  }
  return members;
}

function withPackage(file, read) {
  const fd = fs.openSync(file, fs.constants.O_RDONLY | fs.constants.O_NOFOLLOW);
  try {
    return read(fd, debMembers(fd));
  } finally {
    fs.closeSync(fd);
  }
}

/** One gzip-compressed member, or a refusal naming the compression it has. */
function gzipMember(members, prefix) {
  const name = [...members.keys()].find((candidate) => candidate.startsWith(prefix));
  if (name === undefined) throw new Error("deb_archive_invalid");
  if (name !== `${prefix}.gz`) throw new Error("deb_archive_compression_unsupported");
  return members.get(name);
}

/**
 * Where a Debian package keeps its installed files: the byte range of its
 * `data.tar.gz` member, which `tar -xz` reads as is. Throws for anything else,
 * including another compression, so the caller never streams a guess.
 */
export function debDataArchive(file) {
  return withPackage(file, (_fd, members) => gzipMember(members, "data.tar"));
}

/** The `control` file of a gzip tar, read from ustar headers. */
function controlFile(tar) {
  for (let offset = 0; offset + TAR_BLOCK <= tar.length; ) {
    const header = tar.subarray(offset, offset + TAR_BLOCK);
    if (header.every((byte) => byte === 0)) break;
    const name = header.subarray(0, 100).toString("latin1").replace(/\0.*$/s, "");
    const size = Number.parseInt(header.subarray(124, 136).toString("latin1").trim(), 8);
    if (!Number.isSafeInteger(size) || size < 0) break;
    const body = offset + TAR_BLOCK;
    if (name === "./control" || name === "control") {
      return tar.subarray(body, body + size).toString("utf8");
    }
    offset = body + Math.ceil(size / TAR_BLOCK) * TAR_BLOCK;
  }
  throw new Error("deb_archive_invalid");
}

/** `Installed-Size`, in KiB, as dpkg reads it from a gzip control member. */
function installedSizeKiB(compressed) {
  const control = controlFile(gunzipSync(compressed, { maxOutputLength: 8 * MAX_CONTROL_BYTES }));
  const size = /^Installed-Size:\s*(\d{1,12})\s*$/m.exec(control)?.[1];
  if (size === undefined) throw new Error("deb_archive_invalid");
  return Number(size);
}

/** The package's `Installed-Size`, in KiB, as dpkg reads it. */
export function debInstalledSizeKiB(file) {
  return withPackage(file, (fd, members) => {
    const member = gzipMember(members, "control.tar");
    if (member.size > MAX_CONTROL_BYTES) throw new Error("deb_archive_invalid");
    const compressed = Buffer.alloc(member.size);
    fs.readSync(fd, compressed, 0, member.size, member.offset);
    return installedSizeKiB(compressed);
  });
}

/**
 * The package's `Installed-Size` from `head`, its first bytes, without the
 * rest: `{ sizeKiB }`, or `{ needBytes }` when the control member ends past
 * `head`. The control member comes before the installed files.
 */
export function debInstalledSizeFromHead(head) {
  if (head.subarray(0, MAGIC.length).toString("latin1") !== MAGIC) {
    throw new Error("deb_archive_invalid");
  }
  let offset = MAGIC.length;
  for (let index = 0; index < MAX_MEMBERS; index += 1) {
    if (offset + HEADER_BYTES > head.length) return { needBytes: offset + HEADER_BYTES };
    const member = parseMemberHeader(head.subarray(offset, offset + HEADER_BYTES));
    if (member === null) throw new Error("deb_archive_invalid");
    const start = offset + HEADER_BYTES;
    if (member.name.startsWith("control.tar")) {
      if (member.name !== "control.tar.gz") throw new Error("deb_archive_compression_unsupported");
      if (member.size > MAX_CONTROL_BYTES) throw new Error("deb_archive_invalid");
      if (start + member.size > head.length) return { needBytes: start + member.size };
      return { sizeKiB: installedSizeKiB(head.subarray(start, start + member.size)) };
    }
    offset = start + member.size + (member.size % 2);
  }
  throw new Error("deb_archive_invalid");
}
