import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import zlib from "node:zlib";
import { afterEach, expect, test } from "vitest";
import { writeGzipTar } from "./gzip-tar.mjs";

const roots = [];
afterEach(() => {
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});

function scratch() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "dure-gzip-tar-"));
  roots.push(root);
  return root;
}

const packaged = (stat) => (stat.isDirectory() || stat.mode & 0o111 ? 0o755 : 0o644);

/** Every entry below `directory`, as comparable lines. */
function listing(directory) {
  const lines = [];
  const walk = (prefix) => {
    for (const name of fs.readdirSync(path.join(directory, prefix)).sort()) {
      const relative = prefix ? `${prefix}/${name}` : name;
      const file = path.join(directory, relative);
      const stat = fs.lstatSync(file);
      if (stat.isSymbolicLink()) lines.push(`${relative} -> ${fs.readlinkSync(file)}`);
      else if (stat.isDirectory()) {
        lines.push(`${relative}/ ${(stat.mode & 0o777).toString(8)}`);
        walk(relative);
      } else lines.push(`${relative} ${(stat.mode & 0o777).toString(8)} ${fs.readFileSync(file, "utf8")}`);
    }
  };
  walk("");
  return lines;
}

/** A tree shaped like the Dure CLI payload, with a path longer than ustar's
 * 100-byte name field. */
function payloadTree(root) {
  const version = path.join(root, "dure-cli/versions/0.2.63+fixture");
  const deep = path.join(version, "lib", "a".repeat(60), "b".repeat(30));
  fs.mkdirSync(deep, { recursive: true });
  fs.writeFileSync(path.join(version, "lib/node"), "an executable", { mode: 0o700 });
  fs.writeFileSync(path.join(version, "lib/data.json"), "{}", { mode: 0o600 });
  fs.writeFileSync(path.join(deep, "module.mjs"), "x".repeat(1000));
  fs.writeFileSync(path.join(version, "empty"), "");
  fs.symlinkSync("versions/0.2.63+fixture", path.join(root, "dure-cli/current"));
  fs.symlinkSync("node", path.join(version, "lib/dure"));
  return path.join(root, "dure-cli");
}

test("writes a gzip tar that tar unpacks to the same tree, with the given modes and root as owner", async () => {
  const source = scratch();
  payloadTree(source);
  const output = path.join(scratch(), "payload.tar.gz");

  await writeGzipTar({ directory: source, name: "dure-cli", output, mode: packaged });

  const unpacked = scratch();
  execFileSync("tar", ["-xpzf", output, "-C", unpacked]);
  expect(fs.readdirSync(unpacked)).toEqual(["dure-cli"]);
  const deep = `versions/0.2.63+fixture/lib/${"a".repeat(60)}`;
  expect(listing(path.join(unpacked, "dure-cli"))).toEqual([
    "current -> versions/0.2.63+fixture",
    "versions/ 755",
    "versions/0.2.63+fixture/ 755",
    "versions/0.2.63+fixture/empty 644 ",
    "versions/0.2.63+fixture/lib/ 755",
    `${deep}/ 755`,
    `${deep}/${"b".repeat(30)}/ 755`,
    `${deep}/${"b".repeat(30)}/module.mjs 644 ${"x".repeat(1000)}`,
    "versions/0.2.63+fixture/lib/data.json 644 {}",
    "versions/0.2.63+fixture/lib/dure -> node",
    "versions/0.2.63+fixture/lib/node 755 an executable",
  ]);

  const entries = execFileSync("tar", ["-tvzf", output, "--numeric-owner"], { encoding: "utf8" })
    .trim().split("\n");
  // Parents come first and children in name order; every entry is 0:0.
  expect(entries.map((line) => line.split(/\s+/).find((field) => field.startsWith("dure-cli")))).toEqual([
    "dure-cli/",
    "dure-cli/current",
    "dure-cli/versions/",
    "dure-cli/versions/0.2.63+fixture/",
    "dure-cli/versions/0.2.63+fixture/empty",
    "dure-cli/versions/0.2.63+fixture/lib/",
    `dure-cli/versions/0.2.63+fixture/lib/${"a".repeat(60)}/`,
    `dure-cli/versions/0.2.63+fixture/lib/${"a".repeat(60)}/${"b".repeat(30)}/`,
    `dure-cli/versions/0.2.63+fixture/lib/${"a".repeat(60)}/${"b".repeat(30)}/module.mjs`,
    "dure-cli/versions/0.2.63+fixture/lib/data.json",
    "dure-cli/versions/0.2.63+fixture/lib/dure",
    "dure-cli/versions/0.2.63+fixture/lib/node",
  ]);
  for (const line of entries) expect(line).toMatch(/^\S+\s+(?:\d+\s+)?0[/ ]\s*0\s/);

  // Whole 20-block records, as tar writers pad them.
  const archive = fs.readFileSync(output);
  const tarBytes = zlib.gunzipSync(archive);
  expect(tarBytes.length % 10240).toBe(0);
  // One gzip member, whose trailer gives the whole unpacked size, as
  // dure backend install and --check read it.
  const member = zlib.inflateRawSync(archive.subarray(10), { info: true });
  expect(member.engine.bytesWritten).toBe(archive.length - 18);
  expect(archive.readUInt32LE(archive.length - 4)).toBe(tarBytes.length);
});

test("refuses a path or link ustar can't hold, and an existing output", async () => {
  const source = scratch();
  fs.mkdirSync(path.join(source, "dure-cli"));
  fs.writeFileSync(path.join(source, "dure-cli", "n".repeat(101)), "");
  const output = path.join(scratch(), "payload.tar.gz");
  await expect(writeGzipTar({ directory: source, name: "dure-cli", output, mode: packaged }))
    .rejects.toThrow("tar_path_too_long");
  expect(fs.existsSync(output)).toBe(false);

  const links = scratch();
  fs.mkdirSync(path.join(links, "dure-cli"));
  fs.symlinkSync("t".repeat(101), path.join(links, "dure-cli", "link"));
  await expect(writeGzipTar({ directory: links, name: "dure-cli", output: path.join(scratch(), "x.tar.gz"), mode: packaged }))
    .rejects.toThrow("tar_field_too_long");

  const existing = path.join(scratch(), "existing.tar.gz");
  fs.writeFileSync(existing, "kept");
  fs.rmSync(path.join(links, "dure-cli", "link"));
  await expect(writeGzipTar({ directory: links, name: "dure-cli", output: existing, mode: packaged }))
    .rejects.toThrow(/EEXIST/);
  expect(fs.readFileSync(existing, "utf8")).toBe("kept");
});
