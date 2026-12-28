// The SSH Host programs of a release: their names, where a build stages them,
// and the check that published archives hold what an app lists (#4117).
import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { isDeepStrictEqual } from "node:util";
import { debDataArchive } from "../../cli/lib/deb-archive.mjs";

export const MAC_HOST = "aarch64-apple-darwin";
const LINUX_HOSTS = Object.freeze(["aarch64-unknown-linux-musl", "x86_64-unknown-linux-musl"]);

/** The platforms a release publishes programs for. A Linux app lists the
 * Linux ones only. */
export const HOST_TOOL_TRIPLES = Object.freeze([MAC_HOST, ...LINUX_HOSTS]);

/** The lists among `listed` that a Linux app has. */
export const linuxHostTools = (listed) =>
  Object.fromEntries(Object.entries(listed).filter(([triple]) => triple !== MAC_HOST));

/** Refuse staged platforms other than an app's, the Linux one's or the Mac
 * one's, which publishes the archives. */
export function requireHostToolTriples(triples, { publishes }) {
  const expected = publishes ? HOST_TOOL_TRIPLES : LINUX_HOSTS;
  if (!isDeepStrictEqual([...triples].sort(), [...expected])) {
    throw new Error(`host_tools_platforms_mismatch: staged ${triples.join(", ") || "none"}, expected ${expected.join(", ")}`);
  }
}

/** Each program and its place below the staged `resources`. */
export const HOST_TOOLS = Object.freeze({
  hmux: (triple) => `hmux-remote/${triple}/bin/hmux`,
  "hmux-runtime": (triple) => `hmux-remote/${triple}/bin/hmux-runtime`,
  "dure-git-checkout-helper": (triple) => `remote-git-checkout-helper/${triple}/dure-git-checkout-helper`,
});

/** The one top entry of an archive. */
export const HOST_TOOLS_ROOT = "host-tools";

export const hostToolArchive = (version, triple) => `Dure_host-tools_${version}_${triple}.tar.gz`;

export const isHostToolArchive = (name) => /^Dure_host-tools_[^/]+\.tar\.gz$/.test(name);

/** The size and SHA-256 of every program in `directory`, and nothing else in it. */
export function listHostTools(directory) {
  const names = Object.keys(HOST_TOOLS);
  if (!isDeepStrictEqual(fs.readdirSync(directory).sort(), [...names].sort())) {
    throw new Error("host_tools_set_mismatch");
  }
  return Object.fromEntries(names.map((name) => {
    const file = path.join(directory, name);
    const stat = fs.lstatSync(file);
    if (!stat.isFile() || stat.size === 0) throw new Error(`host_tools_not_a_file: ${name}`);
    return [name, { size: stat.size, sha256: createHash("sha256").update(fs.readFileSync(file)).digest("hex") }];
  }));
}

/** The lists an app carries below its `hmux-remote` resources, by platform: the
 * release that has the programs, and the size and SHA-256 of each. */
export function appHostTools(lists) {
  if (!fs.existsSync(lists)) return {};
  return Object.fromEntries(fs.readdirSync(lists).sort()
    .map((triple) => [triple, path.join(lists, triple, "download.json")])
    .filter(([, file]) => fs.existsSync(file))
    .map(([triple, file]) => {
      // The app would use these and never download.
      if (fs.existsSync(path.join(lists, triple, "bin"))) throw new Error(`host_tools_still_carried: ${triple}`);
      const { version, files } = JSON.parse(fs.readFileSync(file, "utf8"));
      return [triple, { version, files }];
    }));
}

/** Refuse a list that names another release than `version`: the app downloads
 * from the release its list names. */
function requireListsOf(version, listed) {
  for (const [triple, list] of Object.entries(listed)) {
    if (list.version !== version) {
      throw new Error(`host_tools_version_mismatch: the list for ${triple} names ${list.version}, the release is ${version}`);
    }
  }
}

/** The lists a finished Debian package carries, by platform. The Linux build
 * checks that the AppImage it made beside the package has the same (#4117). */
export function debHostTools(deb) {
  const { offset, size } = debDataArchive(deb);
  const data = Buffer.alloc(size);
  const fd = fs.openSync(deb, "r");
  try {
    if (fs.readSync(fd, data, 0, size, offset) !== size) throw new Error("deb_archive_invalid");
  } finally {
    fs.closeSync(fd);
  }
  const unpacked = fs.mkdtempSync(path.join(os.tmpdir(), "dure-deb-host-tools-"));
  const lists = "./usr/lib/Dure/resources/hmux-remote";
  try {
    // A package without that folder has no lists, which the caller then sees.
    spawnSync("tar", ["-xzf", "-", "-C", unpacked, lists], { input: data, stdio: ["pipe", "ignore", "ignore"] });
    return appHostTools(path.join(unpacked, lists));
  } finally {
    fs.rmSync(unpacked, { recursive: true, force: true });
  }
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

/** Refuse unless each AppImage of `version` in `directory` lists the programs
 * the Debian package of its architecture lists. That list is compared with the
 * archives wherever a release is checked; an AppImage opens only on Linux, so
 * this runs once, on the bytes the release then signs. */
export function checkAppImageHostTools(directory, version, extract = extractAppImageFiles) {
  const folder = "usr/lib/Dure/resources/hmux-remote";
  for (const [image, deb] of [["amd64", "amd64"], ["aarch64", "arm64"]].map(([a, d]) =>
    [`Dure_${version}_${a}.AppImage`, `Dure_${version}_${d}.deb`])) {
    const work = fs.mkdtempSync(path.join(os.tmpdir(), "dure-appimage-host-tools-"));
    try {
      const output = path.join(work, "files");
      extract(path.join(directory, image), output, folder);
      const listed = appHostTools(path.join(output, folder));
      if (!isDeepStrictEqual(listed, debHostTools(path.join(directory, deb)))) {
        throw new Error(`host_tools_linux_package_mismatch: ${image}`);
      }
      requireHostToolTriples(Object.keys(listed), { publishes: false });
      requireListsOf(version, listed);
    } finally {
      fs.rmSync(work, { recursive: true, force: true });
    }
  }
}

/** Refuse unless `directory` has one archive of `version` for each platform the app lists,
 * no other, and each holds the listed programs. Returns the lists. */
export function checkHostToolArchives(lists, directory, version) {
  const listed = appHostTools(lists);
  requireListsOf(version, listed);
  const archives = fs.readdirSync(directory).filter(isHostToolArchive).sort();
  const triples = Object.keys(listed);
  if (!isDeepStrictEqual(archives, triples.map((triple) => hostToolArchive(version, triple)).sort())) {
    throw new Error(`host_tools_archives_mismatch: the app lists ${triples.join(", ") || "none"}, the release has ${archives.join(", ") || "none"}`);
  }
  for (const triple of triples) {
    const unpacked = fs.mkdtempSync(path.join(os.tmpdir(), "dure-host-tools-"));
    try {
      execFileSync("tar", ["-xzf", path.join(directory, hostToolArchive(version, triple)), "-C", unpacked]);
      if (!isDeepStrictEqual(listHostTools(path.join(unpacked, HOST_TOOLS_ROOT)), listed[triple].files)) {
        throw new Error(`host_tools_digest_mismatch: ${triple}`);
      }
    } finally {
      fs.rmSync(unpacked, { recursive: true, force: true });
    }
  }
  return listed;
}
