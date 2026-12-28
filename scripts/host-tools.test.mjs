import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, beforeEach, expect, test } from "vitest";
import { packHostTools } from "./host-tools.mjs";
import { debWithHostTools, writeHostToolLists } from "./fixtures/host-tools-deb.mjs";
import { appImageFileSystemOffset } from "./lib/linux-package-files.mjs";
import {
  checkAppImageHostTools,
  checkHostToolArchives,
  HOST_TOOLS,
  hostToolArchive,
} from "./lib/host-tools.mjs";

const triples = ["aarch64-apple-darwin", "aarch64-unknown-linux-musl", "x86_64-unknown-linux-musl"];
let root;
let resources;
beforeEach(() => {
  root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-host-tools-test-"));
  resources = path.join(root, "src-tauri/resources");
  const write = (file, text) => {
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, text);
  };
  write(path.join(root, "src-tauri/tauri.conf.json"), JSON.stringify({ version: "1.2.3" }));
  for (const triple of triples) {
    write(path.join(resources, "hmux-remote", triple, "install.json"), `{"targetTriple":"${triple}"}`);
    for (const [name, staged] of Object.entries(HOST_TOOLS)) write(path.join(resources, staged(triple)), `${triple} ${name}`);
  }
  // The checkout keeps these beside the platforms' folders.
  write(path.join(resources, "hmux-remote/README.md"), "readme");
  write(path.join(resources, "remote-git-checkout-helper/artifact/checkout-helper.json"), "{}");
});
afterEach(() => fs.rmSync(root, { recursive: true, force: true }));

test("a release lists every program's size and digest and publishes one archive for each platform", async () => {
  const archives = path.join(root, "archives");
  expect(await packHostTools({ root, archives })).toEqual(triples);
  expect(fs.readdirSync(archives).sort()).toEqual(triples.map((triple) => hostToolArchive("1.2.3", triple)));
  const lists = path.join(resources, "host-tools");
  // What the app carries: no program, only the list and the manifest.
  for (const triple of triples) {
    expect(fs.readdirSync(path.join(lists, triple)).sort()).toEqual(["download.json", "install.json"]);
    expect(fs.readFileSync(path.join(lists, triple, "install.json"), "utf8")).toContain(triple);
    const { schemaVersion, version, files } = JSON.parse(fs.readFileSync(path.join(lists, triple, "download.json"), "utf8"));
    expect([schemaVersion, version]).toEqual([1, "1.2.3"]);
    expect(files).toEqual(Object.fromEntries(Object.keys(HOST_TOOLS).map((name) => {
      const bytes = `${triple} ${name}`;
      return [name, { size: bytes.length, sha256: createHash("sha256").update(bytes).digest("hex") }];
    })));
  }
  expect(Object.keys(checkHostToolArchives(lists, archives, "1.2.3"))).toEqual(triples);
  // The staged programs stay for a build from source.
  expect(fs.existsSync(path.join(resources, HOST_TOOLS.hmux(triples[0])))).toBe(true);
  expect(fs.readdirSync(resources).filter((name) => name.startsWith("."))).toEqual([]);
});

test("the release stops for a missing, extra or different archive", async () => {
  const archives = path.join(root, "archives");
  await packHostTools({ root, archives });
  const lists = path.join(resources, "host-tools");
  const [first, second] = triples.map((triple) => path.join(archives, hostToolArchive("1.2.3", triple)));
  const kept = fs.readFileSync(first);

  fs.rmSync(first);
  expect(() => checkHostToolArchives(lists, archives, "1.2.3")).toThrow("host_tools_archives_mismatch");
  fs.copyFileSync(second, first);
  expect(() => checkHostToolArchives(lists, archives, "1.2.3")).toThrow(`host_tools_digest_mismatch: ${triples[0]}`);
  fs.writeFileSync(first, kept);
  // An app that still carries the programs would never download them.
  fs.mkdirSync(path.join(lists, triples[0], "bin"));
  expect(() => checkHostToolArchives(lists, archives, "1.2.3")).toThrow(`host_tools_still_carried: ${triples[0]}`);
  fs.rmdirSync(path.join(lists, triples[0], "bin"));
  // The app would download from the release its list names.
  expect(() => checkHostToolArchives(lists, archives, "1.2.4")).toThrow("host_tools_version_mismatch");
  fs.copyFileSync(first, path.join(archives, hostToolArchive("1.2.3", "other")));
  expect(() => checkHostToolArchives(lists, archives, "1.2.3")).toThrow("host_tools_archives_mismatch");
});

test("a staged platform too many or too few stops the build", async () => {
  // Without archives this is the Linux app's build, which has no Mac programs.
  await expect(packHostTools({ root })).rejects.toThrow("host_tools_platforms_mismatch");
  fs.rmSync(path.join(resources, "hmux-remote", triples[0]), { recursive: true });
  expect(await packHostTools({ root })).toEqual(triples.slice(1));
  await expect(packHostTools({ root, archives: path.join(root, "archives") })).rejects.toThrow("host_tools_platforms_mismatch");
  expect(fs.existsSync(path.join(root, "archives"))).toBe(false);
});

test("an AppImage that lists other programs than its Debian package is not signed", () => {
  const packages = path.join(root, "packages");
  fs.mkdirSync(packages);
  const lists = Object.fromEntries(triples.slice(1).map((triple) => [triple, { version: "1.2.3", files: { hmux: { size: 1, sha256: "a".repeat(64) } } }]));
  for (const arch of ["amd64", "arm64"]) {
    const work = path.join(root, arch);
    fs.mkdirSync(work);
    fs.writeFileSync(path.join(packages, `Dure_1.2.3_${arch}.deb`), debWithHostTools(work, lists));
  }
  const check = (inside) => checkAppImageHostTools(packages, "1.2.3", (image, output, folder) =>
    writeHostToolLists(path.join(output, folder), inside(path.basename(image))));
  expect(() => check(() => lists)).not.toThrow();
  const other = { ...lists, [triples[1]]: { version: "1.2.3", files: { hmux: { size: 1, sha256: "b".repeat(64) } } } };
  expect(() => check((image) => image.includes("aarch64") ? other : lists))
    .toThrow("host_tools_linux_package_mismatch: Dure_1.2.3_aarch64.AppImage");
  expect(() => check(() => ({}))).toThrow("host_tools_linux_package_mismatch");
});

test("an AppImage's file system starts after its program's section headers", () => {
  const image = path.join(root, "Dure.AppImage");
  const bytes = Buffer.alloc(300);
  bytes.write("\x7fELF", 0, "latin1");
  bytes.writeBigUInt64LE(100n, 0x28);
  bytes.writeUInt16LE(64, 0x3a);
  bytes.writeUInt16LE(2, 0x3c);
  bytes.write("hsqs", 228, "latin1");
  fs.writeFileSync(image, bytes);
  expect(appImageFileSystemOffset(image)).toBe(228);
  fs.writeFileSync(image, bytes.fill(0, 228));
  expect(() => appImageFileSystemOffset(image)).toThrow("appimage_file_system_not_found");
});

test("an app that carries its programs has no archives", () => {
  const files = path.join(root, "files");
  fs.mkdirSync(files);
  expect(checkHostToolArchives(path.join(resources, "hmux-remote"), files, "1.2.3")).toEqual({});
  fs.writeFileSync(path.join(files, hostToolArchive("1.2.3", triples[0])), "archive");
  expect(() => checkHostToolArchives(path.join(resources, "hmux-remote"), files, "1.2.3")).toThrow("host_tools_archives_mismatch");
});
