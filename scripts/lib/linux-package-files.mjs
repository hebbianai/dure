// Read release packages for either architecture without starting them.
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import { debDataArchive } from "../../cli/lib/deb-archive.mjs";

export function debDataBytes(deb) {
  const { offset, size } = debDataArchive(deb);
  const data = Buffer.alloc(size);
  const fd = fs.openSync(deb, "r");
  try {
    if (fs.readSync(fd, data, 0, size, offset) !== size) throw new Error("deb_archive_invalid");
  } finally {
    fs.closeSync(fd);
  }
  return data;
}

/** Where an AppImage's file system starts: right after the ELF program that
 * mounts it, which ends with its section headers. */
export function appImageFileSystemOffset(image) {
  const fd = fs.openSync(image, "r");
  try {
    const header = Buffer.alloc(64);
    fs.readSync(fd, header, 0, 64, 0);
    const offset = Number(header.readBigUInt64LE(0x28)) + header.readUInt16LE(0x3a) * header.readUInt16LE(0x3c);
    const magic = Buffer.alloc(4);
    if (Number.isSafeInteger(offset)) fs.readSync(fd, magic, 0, 4, offset);
    if (header.toString("latin1", 0, 4) !== "\x7fELF" || magic.toString("latin1") !== "hsqs") {
      throw new Error("appimage_file_system_not_found");
    }
    return offset;
  } finally {
    fs.closeSync(fd);
  }
}

export const extractAppImageFiles = (image, output, ...files) => execFileSync("unsquashfs",
  ["-no-progress", "-offset", String(appImageFileSystemOffset(image)), "-dest", output, image, ...files],
  { stdio: ["ignore", "ignore", "inherit"] });
