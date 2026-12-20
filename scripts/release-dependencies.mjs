#!/usr/bin/env node
// Compiled third-party crates that one release of main hands to the next
// (#2866). A release builds on a fresh VM, where Cargo would compile every
// crate again, though the dependencies rarely change. A release of main keeps
// their Cargo outputs as an artifact of its own run, and the next release
// starts from them: Cargo compiles the release's own crates, and the
// dependencies that changed.
//
// Only an artifact of a release.yml dispatch on protected main that built its
// workflow commit is used, never a cache entry: any job that runs on main can
// write the repository's caches, and only the jobs of a release run write that
// run's artifacts.
//
//   find <artifact>                 the newest such run that keeps it, as step outputs
//   pack <archive> <workspace>...   the third-party units the workspaces' own crates use, as a tar archive
//   unpack <archive> <workspace>... the archive into their Cargo targets, whole targets or none
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { gitHubApi } from "./lib/github-api.mjs";
import { mainReleaseRunRefusal, releaseSelectionReader } from "./lib/release-version-floor.mjs";

// Release runs searched for an artifact, newest first.
const RUNS = 30;
// The folders of a Cargo profile that hold the entries of its compiled units.
const UNIT_FOLDERS = [".fingerprint", "build", "deps"];
// A profile folder is found this many levels below a Cargo target at most, as
// in hmux/target/remote-agent-tools-build/<triple>/release.
const PROFILE_DEPTH = 4;
const WORKSPACE = /^[A-Za-z0-9_-]+(?:\/[A-Za-z0-9_-]+)*$/;
const ARTIFACT = /^release-dependencies-[a-z0-9_-]+$/;
// Cargo names a unit's entries <crate>-<16 hex digits>: its fingerprint and
// build-script folders so, its compiled files with an extension after that,
// and a library's files with a lib prefix.
const UNIT_ENTRY = /^(.+)-([0-9a-f]{16})(?:\..*)?$/;

/**
 * The names a workspace's own crates give their Cargo outputs: every package
 * that comes from a path, by Cargo.lock, and every target of a member, by
 * `cargo metadata --no-deps`. Cargo recompiles those for each release anyway,
 * as its checkout is new.
 */
export function ownCrateNames({ lockfile, metadata }) {
  const names = new Set();
  const add = (name) => {
    names.add(name);
    names.add(name.replaceAll("-", "_"));
  };
  for (const block of lockfile.split(/^\[\[package\]\]$/m).slice(1)) {
    const name = /^name = "([^"]+)"$/m.exec(block)?.[1];
    if (name && !/^source = /m.test(block)) add(name);
  }
  for (const pkg of metadata.packages ?? []) {
    add(pkg.name);
    for (const target of pkg.targets ?? []) add(target.name);
  }
  return names;
}

function isOwn(crate, own) {
  return own.has(crate) || (crate.startsWith("lib") && own.has(crate.slice(3)));
}

const isDirectory = (folder) => fs.statSync(folder, { throwIfNoEntry: false })?.isDirectory() === true;

/** The profile folders under `target`, relative to `root`: those with Cargo's .fingerprint. */
function profileFolders(root, target) {
  const profiles = [];
  const visit = (folder, depth) => {
    const absolute = path.join(root, folder);
    if (isDirectory(path.join(absolute, ".fingerprint"))) {
      profiles.push(folder);
      return;
    }
    if (depth === 0) return;
    for (const child of fs.readdirSync(absolute, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
      if (child.isDirectory()) visit(path.join(folder, child.name), depth - 1);
    }
  };
  if (isDirectory(path.join(root, target))) visit(target, PROFILE_DEPTH);
  return profiles;
}

// Cargo writes each fingerprint of a unit as <name> with its hash, 16 hex
// digits of the number's little-endian bytes, and <name>.json, whose "deps"
// list the fingerprint numbers of the units it was built from. The numbers
// are read as text: they don't fit a JavaScript number.
function fingerprintHash(number) {
  const bytes = Buffer.alloc(8);
  bytes.writeBigUInt64LE(BigInt(number));
  return bytes.toString("hex");
}
function unitFingerprints(folder) {
  const hashes = [];
  const dependencies = [];
  for (const file of fs.readdirSync(folder).filter((name) => name.endsWith(".json"))) {
    const hash = fs.readFileSync(path.join(folder, file.slice(0, -".json".length)), { encoding: "utf8", flag: "r" });
    hashes.push(hash.trim());
    const list = /"deps":\[((?:\[[^\]]*\],?)*)\]/.exec(fs.readFileSync(path.join(folder, file), "utf8"))?.[1] ?? "";
    for (const [, number] of list.matchAll(/\[\d+,"[^"]*",(?:true|false),(\d+)\]/g)) dependencies.push(fingerprintHash(number));
  }
  return { hashes, dependencies };
}

/**
 * The entries of the third-party units under `targets`, relative to `root`,
 * that the workspaces' own crates were built from, directly or through other
 * units, by Cargo's fingerprints. Own crates' units are compiled by every
 * release and never kept, so the ones present are this build's: what they
 * don't reach, such as a version an update replaced or the outputs of an
 * earlier toolchain, is left behind, with final programs, bundles and
 * incremental state.
 */
export function dependencyEntries(root, targets, own) {
  const units = [];
  const byHash = new Map();
  for (const profile of targets.flatMap((target) => profileFolders(root, target))) {
    const fingerprints = path.join(root, profile, ".fingerprint");
    for (const name of fs.readdirSync(fingerprints).sort()) {
      const match = UNIT_ENTRY.exec(name);
      const folder = path.join(fingerprints, name);
      if (!match || !isDirectory(folder)) continue;
      let fingerprint;
      try {
        fingerprint = unitFingerprints(folder);
      } catch {
        continue;
      }
      const unit = { profile, id: match[2], own: isOwn(match[1], own), ...fingerprint };
      units.push(unit);
      for (const hash of fingerprint.hashes) byHash.set(hash, unit);
    }
  }
  const reached = new Set(units.filter((unit) => unit.own));
  const pending = [...reached];
  while (pending.length > 0) {
    for (const hash of pending.pop().dependencies) {
      const unit = byHash.get(hash);
      if (unit && !reached.has(unit)) {
        reached.add(unit);
        pending.push(unit);
      }
    }
  }
  const kept = new Map();
  for (const unit of reached) {
    if (unit.own) continue;
    if (!kept.has(unit.profile)) kept.set(unit.profile, new Set());
    kept.get(unit.profile).add(unit.id);
  }
  const entries = [];
  for (const [profile, ids] of kept) {
    for (const units of UNIT_FOLDERS) {
      const folder = path.join(root, profile, units);
      if (!isDirectory(folder)) continue;
      for (const entry of fs.readdirSync(folder).sort()) {
        const match = UNIT_ENTRY.exec(entry);
        if (match && ids.has(match[2]) && !fs.lstatSync(path.join(folder, entry)).isSymbolicLink())
          entries.push(path.join(profile, units, entry));
      }
    }
  }
  return entries.sort();
}

function workspaceNames(root, workspace) {
  const manifest = path.join(root, workspace, "Cargo.toml");
  const metadata = JSON.parse(
    execFileSync("cargo", ["metadata", "--no-deps", "--format-version", "1", "--manifest-path", manifest], {
      cwd: root,
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
      stdio: ["ignore", "pipe", "inherit"],
    }),
  );
  return ownCrateNames({ lockfile: fs.readFileSync(path.join(root, workspace, "Cargo.lock"), "utf8"), metadata });
}

/** Writes the third-party units the workspaces' own crates use to `archive`; returns how many entries it holds. */
export function pack(archive, workspaces, { root = process.cwd(), names = workspaceNames } = {}) {
  const own = new Set(workspaces.flatMap((workspace) => [...names(root, workspace)]));
  const entries = dependencyEntries(root, workspaces.map((workspace) => `${workspace}/target`), own);
  if (entries.length === 0) {
    console.log("No compiled third-party crates to keep");
    return 0;
  }
  fs.mkdirSync(path.dirname(archive), { recursive: true });
  const list = `${archive}.list`;
  fs.writeFileSync(list, `${entries.join("\n")}\n`);
  try {
    execFileSync("tar", ["-cf", archive, "-C", root, "-T", list], { stdio: "inherit" });
  } finally {
    fs.rmSync(list, { force: true });
  }
  const megabytes = Math.round(fs.statSync(archive).size / (1024 * 1024));
  console.log(`Kept ${entries.length} entries of compiled third-party crates in ${megabytes} MB`);
  return entries.length;
}

/**
 * Puts `archive` into the workspaces' Cargo targets, which must not exist yet.
 * An archive with anything outside them is refused whole. It is extracted
 * beside the archive first, and each target moves into place only once all of
 * it is there, so a failed or stopped extraction leaves no target behind:
 * Cargo then compiles every crate, as without it.
 */
export function unpack(archive, workspaces, { root = process.cwd(), run = execFileSync } = {}) {
  const targets = workspaces.map((workspace) => `${workspace}/target`);
  const present = targets.filter((target) => fs.existsSync(path.join(root, target)));
  if (present.length > 0) {
    console.log(`Not unpacking compiled dependencies: ${present.join(", ")} exists already`);
    return false;
  }
  const members = run("tar", ["-tf", archive], { encoding: "utf8", maxBuffer: 512 * 1024 * 1024 })
    .split("\n")
    .filter(Boolean);
  const outside = members.find(
    (member) => member.split("/").includes("..") || !targets.some((target) => member.startsWith(`${target}/`)),
  );
  if (outside !== undefined) throw new Error(`the archive holds ${outside}, outside the Cargo targets`);
  const staging = fs.mkdtempSync(path.join(path.dirname(path.resolve(archive)), "unpacked-"));
  try {
    run("tar", ["-xf", archive, "-C", staging], { stdio: "inherit" });
    for (const target of targets) {
      if (!fs.existsSync(path.join(staging, target))) continue;
      fs.mkdirSync(path.dirname(path.join(root, target)), { recursive: true });
      fs.renameSync(path.join(staging, target), path.join(root, target));
    }
  } finally {
    fs.rmSync(staging, { recursive: true, force: true });
  }
  console.log(`Unpacked ${members.length} entries of compiled dependencies`);
  return true;
}

function selectionReader(repository) {
  return releaseSelectionReader((runId, directory) =>
    execFileSync("gh", ["run", "download", runId, "--repo", repository, "--name", "release-selection", "--dir", directory], {
      stdio: ["ignore", "inherit", "inherit"],
      timeout: 120_000,
    }),
  );
}

/**
 * Why the release run `run` may not hand on its compiled dependencies, or
 * null. It must be a release.yml dispatch on protected main (see
 * mainReleaseRunRefusal) whose release-selection record, which its source job
 * wrote before anything compiled, says it built its own workflow commit: a
 * release of main itself, not of another source.
 */
function producerRefusal(run, { read, readSelection, repository, workflowSha }) {
  const why = mainReleaseRunRefusal(run, { read, repository, workflowSha });
  if (why !== null) return why;
  let record;
  try {
    record = readSelection(String(run.id));
  } catch {
    return "its release-selection record cannot be read";
  }
  if (String(record?.runId) !== String(run.id) || record.workflowSha !== run.head_sha || record.sourceSha !== run.head_sha)
    return "its release-selection record is not of a release of its own workflow commit";
  return null;
}

/**
 * The newest release run of main, other than `runId`, that keeps the artifact
 * `name`, as { runId, artifactId }, or null. See producerRefusal for which runs
 * count: nothing a pull request, another workflow or another source built is
 * ever used. `read` reads GitHub's REST API, `readSelection` a run's
 * release-selection record; both throw when they cannot.
 */
export function releaseDependencies({ name, read, readSelection, repository, runId, workflowSha, log = console.log }) {
  const runs = read(
    `repos/${repository}/actions/workflows/release.yml/runs?event=workflow_dispatch&branch=main&per_page=${RUNS}`,
  )?.workflow_runs;
  if (!Array.isArray(runs)) throw new Error("the release run listing is not a list");
  for (const run of runs) {
    const id = String(run?.id);
    if (id === String(runId) || !/^[1-9]\d*$/.test(id)) continue;
    const artifacts = read(`repos/${repository}/actions/runs/${id}/artifacts?name=${encodeURIComponent(name)}`)?.artifacts;
    const artifact = Array.isArray(artifacts)
      ? artifacts.find((entry) => entry?.name === name && entry.expired === false && String(entry.workflow_run?.id) === id)
      : undefined;
    if (!artifact || !/^[1-9]\d*$/.test(String(artifact.id))) continue;
    const why = producerRefusal(run, { read, readSelection, repository, workflowSha });
    if (why !== null) {
      log(`Not using ${name} of run ${id}: ${why}`);
      continue;
    }
    log(`Using ${name} of release run ${id}`);
    return { runId: id, artifactId: String(artifact.id) };
  }
  log(`No release run of main keeps ${name}; Cargo compiles every crate`);
  return null;
}

function workspaceArguments(values) {
  if (values.length === 0) throw new Error("name at least one Cargo workspace");
  for (const value of values) {
    if (!WORKSPACE.test(value)) throw new Error(`not a workspace folder below this one: ${value}`);
  }
  return values;
}

function main([command, ...args]) {
  if (command === "find" && args.length === 1 && ARTIFACT.test(args[0])) {
    const repository = process.env.GITHUB_REPOSITORY;
    const found = releaseDependencies({
      name: args[0],
      read: gitHubApi,
      readSelection: selectionReader(repository),
      repository,
      runId: process.env.GITHUB_RUN_ID,
      workflowSha: process.env.GITHUB_SHA,
    });
    if (found) fs.appendFileSync(process.env.GITHUB_OUTPUT, `run-id=${found.runId}\nartifact-id=${found.artifactId}\n`);
  } else if (command === "pack" && args.length >= 2) {
    pack(args[0], workspaceArguments(args.slice(1)));
  } else if (command === "unpack" && args.length >= 2) {
    unpack(args[0], workspaceArguments(args.slice(1)));
  } else {
    throw new Error(
      "usage: release-dependencies.mjs find <release-dependencies-…> | pack <archive> <workspace>... | unpack <archive> <workspace>...",
    );
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) main(process.argv.slice(2));
