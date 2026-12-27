import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, beforeEach, expect, test } from "vitest";
import { packHostTools } from "./host-tools.mjs";
import { checkHostToolArchives, HOST_TOOLS, hostToolArchive } from "./lib/host-tools.mjs";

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
    const { schemaVersion, files } = JSON.parse(fs.readFileSync(path.join(lists, triple, "download.json"), "utf8"));
    expect(schemaVersion).toBe(1);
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
  expect(() => checkHostToolArchives(lists, archives, "1.2.4")).toThrow("host_tools_archives_mismatch");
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

test("an app that carries its programs has no archives", () => {
  const files = path.join(root, "files");
  fs.mkdirSync(files);
  expect(checkHostToolArchives(path.join(resources, "hmux-remote"), files, "1.2.3")).toEqual({});
  fs.writeFileSync(path.join(files, hostToolArchive("1.2.3", triples[0])), "archive");
  expect(() => checkHostToolArchives(path.join(resources, "hmux-remote"), files, "1.2.3")).toThrow("host_tools_archives_mismatch");
});
