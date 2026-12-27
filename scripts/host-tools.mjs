#!/usr/bin/env node

// The programs an SSH Host runs for Dure, as a release publishes them (#4117).
//
// A build from source carries every platform's programs. A release carries
// only their list, the size and SHA-256 of each, and publishes the programs as
// one archive for each platform; the app downloads the archive of its own
// version when a Host first needs it (src-tauri/src/host_tools.rs).
//
//   pack [ARCHIVES]          Write the lists of the staged programs where
//                            src-tauri/tauri.host-tools.conf.json bundles
//                            them, and the archives to the new directory
//                            ARCHIVES. Runs after the programs are signed.
//   pack-for-release         The same into DURE_HOST_TOOLS_ARCHIVES, which only
//                            a release build sets; any other build does nothing.
//   check RESOURCES FILES    Refuse unless the archives in FILES hold exactly
//                            the programs the app with these resources lists.

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { writeGzipTar } from "./lib/gzip-tar.mjs";
import {
  checkHostToolArchives,
  HOST_TOOLS,
  HOST_TOOLS_ROOT,
  hostToolArchive,
  listHostTools,
} from "./lib/host-tools.mjs";

const repositoryRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");

export async function packHostTools({ root = repositoryRoot, archives } = {}) {
  const resources = path.join(root, "src-tauri/resources");
  const { version } = JSON.parse(fs.readFileSync(path.join(root, "src-tauri/tauri.conf.json"), "utf8"));
  const lists = path.join(resources, "host-tools");
  fs.rmSync(lists, { recursive: true, force: true });
  const triples = fs.readdirSync(path.join(resources, "hmux-remote"), { withFileTypes: true })
    .filter((entry) => entry.isDirectory() && !entry.name.startsWith(".")).map((entry) => entry.name).sort();
  if (triples.length === 0) throw new Error("no SSH Host programs are staged");
  if (archives) fs.mkdirSync(archives);
  for (const triple of triples) {
    const stage = fs.mkdtempSync(path.join(resources, ".host-tools-stage-"));
    try {
      const programs = path.join(stage, HOST_TOOLS_ROOT);
      fs.mkdirSync(programs);
      for (const [name, staged] of Object.entries(HOST_TOOLS)) {
        fs.copyFileSync(path.join(resources, staged(triple)), path.join(programs, name));
      }
      fs.mkdirSync(path.join(lists, triple), { recursive: true });
      fs.copyFileSync(path.join(resources, "hmux-remote", triple, "install.json"), path.join(lists, triple, "install.json"));
      fs.writeFileSync(path.join(lists, triple, "download.json"),
        `${JSON.stringify({ schemaVersion: 1, files: listHostTools(programs) }, null, 2)}\n`);
      if (archives) {
        await writeGzipTar({
          directory: stage,
          name: HOST_TOOLS_ROOT,
          output: path.join(archives, hostToolArchive(version, triple)),
          mode: () => 0o755,
        });
      }
    } finally {
      fs.rmSync(stage, { recursive: true, force: true });
    }
  }
  return triples;
}

if (process.argv[1] && fs.realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [command, ...args] = process.argv.slice(2);
  try {
    const release = command === "pack-for-release" && args.length === 0;
    if (release) args.push(...[process.env.DURE_HOST_TOOLS_ARCHIVES].filter(Boolean));
    if (release && args.length === 0) {
      console.log("Not a release: the app carries its SSH Host programs itself");
    } else if (release || (command === "pack" && args.length <= 1)) {
      console.log(`Listed the SSH Host programs of ${(await packHostTools({ archives: args[0] })).join(", ")}`);
    } else if (command === "check" && args.length === 2) {
      const triples = checkHostToolArchives(path.join(args[0], "hmux-remote"), args[1]);
      console.log(triples.length > 0
        ? `The archives hold the SSH Host programs the app lists: ${triples.join(", ")}`
        : "The app carries its SSH Host programs itself");
    } else {
      throw new Error("usage: host-tools.mjs pack [ARCHIVES] | pack-for-release | check RESOURCES FILES");
    }
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
