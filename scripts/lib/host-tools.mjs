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

/** The lists an app carries below its `hmux-remote` resources, by platform. */
export function appHostTools(lists) {
  if (!fs.existsSync(lists)) return {};
  return Object.fromEntries(fs.readdirSync(lists).sort()
    .map((triple) => [triple, path.join(lists, triple, "download.json")])
    .filter(([, file]) => fs.existsSync(file))
    .map(([triple, file]) => [triple, JSON.parse(fs.readFileSync(file, "utf8")).files]));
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

/** Refuse unless `directory` has one archive of `version` for each platform the app lists,
 * no other, and each holds the listed programs. Returns the lists. */
export function checkHostToolArchives(lists, directory, version) {
  const listed = appHostTools(lists);
  const archives = fs.readdirSync(directory).filter(isHostToolArchive).sort();
  const triples = Object.keys(listed);
  if (!isDeepStrictEqual(archives, triples.map((triple) => hostToolArchive(version, triple)).sort())) {
    throw new Error(`host_tools_archives_mismatch: the app lists ${triples.join(", ") || "none"}, the release has ${archives.join(", ") || "none"}`);
  }
  for (const triple of triples) {
    const unpacked = fs.mkdtempSync(path.join(os.tmpdir(), "dure-host-tools-"));
    try {
      execFileSync("tar", ["-xzf", path.join(directory, hostToolArchive(version, triple)), "-C", unpacked]);
      if (!isDeepStrictEqual(listHostTools(path.join(unpacked, HOST_TOOLS_ROOT)), listed[triple])) {
        throw new Error(`host_tools_digest_mismatch: ${triple}`);
      }
    } finally {
      fs.rmSync(unpacked, { recursive: true, force: true });
    }
  }
  return listed;
}
