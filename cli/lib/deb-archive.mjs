import fs from "node:fs";

// A Debian package is an `ar` archive: an 8-byte magic, then members, each a
// 60-byte header and its data padded to an even length. The installed files
// are in one `data.tar.*` member.
const MAGIC = "!<arch>\n";
const HEADER_BYTES = 60;
const HEADER_END = "`\n";
const MAX_MEMBERS = 8;

function header(fd, offset) {
  const bytes = Buffer.alloc(HEADER_BYTES);
  if (fs.readSync(fd, bytes, 0, HEADER_BYTES, offset) !== HEADER_BYTES) return null;
  const text = bytes.toString("latin1");
  const size = text.slice(48, 58).trim();
  if (text.slice(58, 60) !== HEADER_END || !/^\d{1,12}$/.test(size)) return null;
  return { name: text.slice(0, 16).trim().replace(/\/$/, ""), size: Number(size) };
}

/**
 * Where a Debian package keeps its installed files: the byte range of its
 * `data.tar.gz` member, which `tar -xz` reads as is. Throws for anything else,
 * including another compression, so the caller never streams a guess.
 */
export function debDataArchive(file) {
  const fd = fs.openSync(file, fs.constants.O_RDONLY | fs.constants.O_NOFOLLOW);
  try {
    const { size: fileSize } = fs.fstatSync(fd);
    const magic = Buffer.alloc(MAGIC.length);
    fs.readSync(fd, magic, 0, magic.length, 0);
    if (magic.toString("latin1") !== MAGIC) throw new Error("deb_archive_invalid");
    let offset = MAGIC.length;
    for (let index = 0; index < MAX_MEMBERS && offset < fileSize; index++) {
      const member = header(fd, offset);
      const start = offset + HEADER_BYTES;
      if (member === null || start + member.size > fileSize) {
        throw new Error("deb_archive_invalid");
      }
      if (member.name.startsWith("data.tar")) {
        if (member.name !== "data.tar.gz") throw new Error("deb_archive_compression_unsupported");
        return { offset: start, size: member.size };
      }
      offset = start + member.size + (member.size % 2);
    }
    throw new Error("deb_archive_invalid");
  } finally {
    fs.closeSync(fd);
  }
}
