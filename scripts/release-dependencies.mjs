#!/usr/bin/env node
// Compiled third-party crates that one release of main hands to the next
// (#2866). A release builds on a fresh VM, where Cargo would compile every
// crate again, though the dependencies rarely change. A release of main keeps
// their Cargo outputs as an artifact of its own run, and the next release
// starts from them: Cargo compiles the release's own crates, and the
// dependencies that changed.
//
// Only an artifact of a release.yml dispatch on protected main is used, never a
// cache entry: any job that runs on main can write the repository's caches,
// and only the jobs of a release run write that run's artifacts.
//
//   find <artifact>                the newest release run of main keeping it, as step outputs
//   pack <archive> <workspace>...  the workspaces' third-party Cargo outputs, as a tar archive
//   unpack <archive> <workspace>... the archive into their Cargo targets, or none of it
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { gitHubApi } from "./lib/github-api.mjs";
import { mainReleaseRunRefusal } from "./lib/release-version-floor.mjs";

// An output that no release compiled again for this long is left out: a
// version a dependency update replaced, and every output once a toolchain
// update compiled all of them anew. The next release compiles what it needs.
export const KEEP_DAYS = 14;
// Release runs searched for an artifact, newest first.
const RUNS = 30;
// The folders of a Cargo profile that hold one entry per compiled unit.
const UNIT_FOLDERS = [".fingerprint", "build", "deps"];
// A profile folder is found this many levels below a Cargo target at most, as
// in hmux/target/remote-agent-tools-build/<triple>/release.
const PROFILE_DEPTH = 4;
const WORKSPACE = /^[A-Za-z0-9_-]+(?:\/[A-Za-z0-9_-]+)*$/;
const ARTIFACT = /^release-dependencies-[a-z0-9_-]+$/;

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

// Cargo names a unit's entries <crate>-<16 hex digits>, a file with an
// extension after that, and a library's files with a lib prefix.
function isOwn(entry, own) {
  const crate = /^(.+)-[0-9a-f]{16}(?:\..*)?$/.exec(entry)?.[1] ?? entry;
  return own.has(crate) || (crate.startsWith("lib") && own.has(crate.slice(3)));
}

const isDirectory = (folder) => fs.statSync(folder, { throwIfNoEntry: false })?.isDirectory() === true;

// When a unit was last compiled: Cargo rewrites files inside a unit's folder
// without always touching the folder itself.
function compiledAt(entry) {
  const stat = fs.lstatSync(entry);
  if (!stat.isDirectory()) return stat.mtimeMs;
  return Math.max(stat.mtimeMs, ...fs.readdirSync(entry).map((child) => fs.lstatSync(path.join(entry, child)).mtimeMs));
}

/**
 * The entries of third-party units under `target`, relative to `root`, that a
 * build compiled within KEEP_DAYS before `now`. Each profile folder, the one
 * with Cargo's .fingerprint, gives its units' fingerprints, build-script
 * folders and compiled files; its final programs, bundles and incremental
 * state stay behind.
 */
export function dependencyEntries(root, target, own, now = Date.now()) {
  const since = now - KEEP_DAYS * 24 * 60 * 60 * 1000;
  const entries = [];
  const visit = (folder, depth) => {
    const absolute = path.join(root, folder);
    if (isDirectory(path.join(absolute, ".fingerprint"))) {
      for (const units of UNIT_FOLDERS) {
        const unitFolder = path.join(absolute, units);
        if (!isDirectory(unitFolder)) continue;
        for (const entry of fs.readdirSync(unitFolder).sort()) {
          const full = path.join(unitFolder, entry);
          if (isOwn(entry, own) || fs.lstatSync(full).isSymbolicLink() || compiledAt(full) < since) continue;
          entries.push(path.join(folder, units, entry));
        }
      }
      return;
    }
    if (depth === 0) return;
    for (const child of fs.readdirSync(absolute, { withFileTypes: true })) {
      if (child.isDirectory()) visit(path.join(folder, child.name), depth - 1);
    }
  };
  if (isDirectory(path.join(root, target))) visit(target, PROFILE_DEPTH);
  return entries;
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

/** Writes the workspaces' third-party Cargo outputs to `archive`; returns how many entries it holds. */
export function pack(archive, workspaces, { root = process.cwd(), now = Date.now(), names = workspaceNames } = {}) {
  const own = new Set(workspaces.flatMap((workspace) => [...names(root, workspace)]));
  const entries = workspaces.flatMap((workspace) => dependencyEntries(root, `${workspace}/target`, own, now));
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
  console.log(`Kept ${entries.length} compiled third-party units in ${megabytes} MB`);
  return entries.length;
}

/**
 * Puts `archive` into the workspaces' Cargo targets, which must not exist yet.
 * An archive with anything outside them is refused whole, and when extracting
 * fails, the targets go again: Cargo then compiles every crate, as without it.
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
  try {
    run("tar", ["-xf", archive, "-C", root], { stdio: "inherit" });
  } catch (error) {
    for (const target of targets) fs.rmSync(path.join(root, target), { recursive: true, force: true });
    throw error;
  }
  console.log(`Unpacked ${members.length} entries of compiled dependencies`);
  return true;
}

/**
 * The newest release run of main, other than `runId`, that keeps the artifact
 * `name`, as { runId, artifactId }, or null. Each candidate's run must be a
 * release.yml dispatch on protected main (see mainReleaseRunRefusal), so
 * nothing a pull request or another workflow built is ever used. `read` reads
 * GitHub's REST API and throws when it cannot.
 */
export function releaseDependencies({ name, read, repository, runId, workflowSha, log = console.log }) {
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
    const why = mainReleaseRunRefusal(run, { read, repository, workflowSha });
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
    const found = releaseDependencies({
      name: args[0],
      read: gitHubApi,
      repository: process.env.GITHUB_REPOSITORY,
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
