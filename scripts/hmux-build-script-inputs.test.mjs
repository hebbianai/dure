import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { expect, test } from "vitest";

// Once a build script declares any rerun-if line, Cargo reruns it only for the
// inputs it declares. The Linux supply builds each target's sidecars and SSH
// trees in one build directory under different build ids, so an environment
// variable a Hmux build script reads without declaring it would let a later
// build ship the bytes an earlier one compiled.

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const crates = path.join(root, "hmux/crates");

// Cargo sets these for a build script from the unit it builds, so a change in
// one of them is already another unit or another compile of the script.
const CARGO_SET = new Set(["TARGET", "HOST", "OUT_DIR", "PROFILE", "OPT_LEVEL", "DEBUG", "CARGO_MANIFEST_DIR"]);
const CARGO_SET_PREFIXES = ["CARGO_PKG_", "CARGO_CFG_", "CARGO_FEATURE_"];
const cargoSet = (name) => CARGO_SET.has(name) || CARGO_SET_PREFIXES.some((prefix) => name.startsWith(prefix));

function moduleFile(file, name, explicit, isRoot) {
  const directory = path.dirname(file);
  if (explicit) return path.resolve(directory, explicit);
  // A crate root or mod.rs keeps its modules beside it; any other file keeps
  // them in the directory named after it.
  const base = isRoot || path.basename(file) === "mod.rs"
    ? directory
    : path.join(directory, path.basename(file, ".rs"));
  const candidates = [path.join(base, `${name}.rs`), path.join(base, name, "mod.rs")];
  const found = candidates.find((candidate) => fs.existsSync(candidate));
  if (!found) throw new Error(`${path.relative(root, file)} declares module ${name}, found at none of ${candidates.join(", ")}`);
  return found;
}

/** A build script's source and every file it includes or declares as a module. */
function buildScriptSources(file, isRoot = true, seen = new Set()) {
  if (seen.has(file)) return [];
  seen.add(file);
  const source = fs.readFileSync(file, "utf8");
  const sources = [{ file: path.relative(root, file), source }];
  for (const [, included] of source.matchAll(/\binclude!\s*\(\s*"([^"]+)"\s*\)/g)) {
    sources.push(...buildScriptSources(path.resolve(path.dirname(file), included), isRoot, seen));
  }
  for (const [, explicit, name] of source.matchAll(/(?:#\[path\s*=\s*"([^"]+)"\]\s*)?(?:pub(?:\([^)]*\))?\s+)?\bmod\s+([A-Za-z_]\w*)\s*;/g)) {
    sources.push(...buildScriptSources(moduleFile(file, name, explicit, isRoot), false, seen));
  }
  return sources;
}

/** What a build script reads from the environment that Cargo does not rerun it for. */
function undeclaredInputs(sources) {
  const reads = new Set();
  const problems = [];
  const declared = new Set();
  for (const { file, source } of sources) {
    for (const [call, argument] of source.matchAll(/\benv::var(?:_os)?\s*\(([^)]*)\)/g)) {
      const name = /^\s*"(\w+)"\s*$/.exec(argument)?.[1];
      if (name) reads.add(name);
      else problems.push(`${file} reads a variable it does not name: ${call}`);
    }
    for (const [call] of source.matchAll(/\benv::vars(?:_os)?\s*\(/g)) {
      problems.push(`${file} reads every variable: ${call}`);
    }
    for (const [use] of source.matchAll(/\buse\s+std::env::[^;]+;/g)) {
      problems.push(`${file} imports an environment read the scan cannot follow: ${use}`);
    }
    for (const [, name] of source.matchAll(/\b(?:option_env|env)!\s*\(\s*"(\w+)"/g)) reads.add(name);
    for (const [, name] of source.matchAll(/cargo::?rerun-if-env-changed=(\w+)/g)) declared.add(name);
  }
  for (const name of [...reads].sort()) {
    if (!cargoSet(name) && !declared.has(name)) problems.push(`reads ${name} without cargo:rerun-if-env-changed=${name}`);
  }
  return { reads: [...reads].sort(), problems };
}

const buildScripts = fs.readdirSync(crates)
  .filter((crate) => fs.existsSync(path.join(crates, crate, "build.rs")))
  .sort();

test("the build-id crates and every other Hmux build script are scanned", () => {
  expect(buildScripts).toEqual(expect.arrayContaining(["hmux-cli", "hmux-runtime"]));
  for (const crate of ["hmux-cli", "hmux-runtime"]) {
    const sources = buildScriptSources(path.join(crates, crate, "build.rs"));
    expect(sources.map(({ file }) => file)).toEqual([`hmux/crates/${crate}/build.rs`, "hmux/build-support/build_id.rs"]);
    expect(undeclaredInputs(sources).reads).toEqual(["CARGO_MANIFEST_DIR", "CARGO_PKG_VERSION", "HMUX_BUILD_ID", "HMUX_SOURCE_COMMIT", "TARGET"]);
  }
});

test.each(buildScripts)("the %s build script declares every variable it reads", (crate) => {
  expect(undeclaredInputs(buildScriptSources(path.join(crates, crate, "build.rs"))).problems).toEqual([]);
});

test("a build id input without its rerun line fails the scan", () => {
  const sources = buildScriptSources(path.join(crates, "hmux-runtime/build.rs"));
  const withoutCommit = sources.map(({ file, source }) => ({
    file,
    source: source.replace('println!("cargo:rerun-if-env-changed=HMUX_SOURCE_COMMIT");', ""),
  }));
  expect(withoutCommit).not.toEqual(sources);
  expect(undeclaredInputs(withoutCommit).problems).toEqual([
    "reads HMUX_SOURCE_COMMIT without cargo:rerun-if-env-changed=HMUX_SOURCE_COMMIT",
  ]);
});

test("reads the scan cannot name fail it", () => {
  const file = "build.rs";
  expect(undeclaredInputs([{ file, source: 'let name = "HMUX_X"; std::env::var(name);' }]).problems)
    .toEqual(["build.rs reads a variable it does not name: env::var(name)"]);
  expect(undeclaredInputs([{ file, source: "for (key, _) in std::env::vars() {}" }]).problems)
    .toEqual(["build.rs reads every variable: env::vars("]);
  expect(undeclaredInputs([{ file, source: 'use std::env::var;\nvar("HMUX_X");' }]).problems)
    .toEqual(["build.rs imports an environment read the scan cannot follow: use std::env::var;"]);
  expect(undeclaredInputs([{ file, source: 'option_env!("HMUX_X"); env::var_os("TARGET");' }]).problems)
    .toEqual(["reads HMUX_X without cargo:rerun-if-env-changed=HMUX_X"]);
});
