#!/usr/bin/env node
// Builds the app core's test programs once, and runs slices of their tests:
//
//   node scripts/app-core-tests.mjs build <set> [--archive FILE]
//   node scripts/app-core-tests.mjs run <set> [K/N] [--archive FILE]
//
// A set is what `pnpm app:verify:<set>` tests. Compiling the control plane takes
// longer than its tests, so CI compiles each set in one job and runs the slices in
// others (#4359). A slice takes every Nth test of the set, so that the slices are
// together always every test, a new one included. Each program runs its part of a
// slice in one process, as under `cargo test`: the tests share locks in memory that
// keep them from starting backends or asking Hmux at the same time.
import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const REPOSITORY = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const OUTPUT_LIMIT = 1024 * 1024 * 1024;

/** The arguments of each `cargo test` in the package script of `set`. */
export function testCommands(scripts, set) {
  const script = scripts[`app:verify:${set}`];
  if (!script) throw new Error(`package.json has no app:verify:${set}`);
  return script.split(" && ").map((command) => {
    const [program, ...args] = command.split(" ").map((word) => word.replace(/^'(.*)'$/, "$1"));
    if (program !== "cargo" || args[0] !== "test" || args.includes("--")) {
      throw new Error(`app:verify:${set} may only run cargo test on whole programs: ${command}`);
    }
    return args;
  });
}

/** Cargo's steps for one of these commands: `programs` builds its test programs,
 * and `docs` runs its doc tests, which have no program to keep. A command that
 * selects no target has both. */
export function buildSteps(args) {
  if (args.includes("--doc")) return { docs: args };
  const programs = [...args, "--no-run", "--message-format", "json-render-diagnostics"];
  return args.some((arg) => ["--lib", "--bins", "--test"].includes(arg)) ? { programs } : { programs, docs: [...args, "--doc"] };
}

/** What Cargo's JSON messages say it built: the test programs, and the programs
 * that tests start by the path compiled into them. */
export function builtPrograms(messages) {
  const tests = new Map();
  const started = new Set();
  for (const line of messages.split("\n")) {
    if (!line.startsWith("{")) continue;
    const message = JSON.parse(line);
    if (message.reason !== "compiler-artifact" || !message.executable) continue;
    if (message.profile.test) tests.set(message.executable, dirname(message.manifest_path));
    else started.add(message.executable);
  }
  // Sorted, because Cargo names them in the order it finished them.
  return { tests: [...tests].sort().map(([path, directory]) => ({ path, directory })), started: [...started].sort() };
}

/** The names in `program --list --format terse`. */
export function listedTests(output) {
  return output.split("\n").filter((line) => line.endsWith(": test")).map((line) => line.slice(0, -": test".length));
}

/** Slice `index` (from 1) of `count`: every `count`th test over all programs. */
export function sliceOf(programs, index, count) {
  let position = 0;
  return programs.map(({ names, ...program }) => ({
    ...program,
    names: names.filter(() => position++ % count === index - 1),
  }));
}

function parseSlice(text) {
  const match = /^([1-9]\d*)\/([1-9]\d*)$/.exec(text);
  const [index, count] = match ? [Number(match[1]), Number(match[2])] : [];
  if (!match || index > count) throw new Error(`"${text}" is no slice; the second of three is 2/3`);
  return { index, count };
}

const manifestPath = (set) => join(REPOSITORY, "crates/dure-app/target/app-core-tests", `${set}.json`);

function cargo(args, options) {
  console.log(`cargo ${args.join(" ")}`);
  return execFileSync("cargo", args, { cwd: REPOSITORY, ...options });
}

function build(set, archive) {
  const { scripts } = JSON.parse(readFileSync(join(REPOSITORY, "package.json"), "utf8"));
  const tests = [];
  const started = new Set();
  for (const { programs, docs } of testCommands(scripts, set).map(buildSteps)) {
    if (programs) {
      const built = builtPrograms(cargo(programs, { encoding: "utf8", maxBuffer: OUTPUT_LIMIT, stdio: ["ignore", "pipe", "inherit"] }));
      tests.push(...built.tests);
      for (const path of built.started) started.add(path);
    }
    if (docs) cargo(docs, { stdio: "inherit" });
  }
  if (tests.length === 0) throw new Error(`cargo built no test program for ${set}`);
  const manifest = manifestPath(set);
  mkdirSync(dirname(manifest), { recursive: true });
  // The checkout's path is compiled into the programs.
  writeFileSync(manifest, `${JSON.stringify({ checkout: REPOSITORY, tests }, null, 2)}\n`);
  if (!archive) return;
  const files = [manifest, ...tests.map(({ path }) => path), ...started].map((path) => relative(REPOSITORY, path));
  execFileSync("tar", ["--zstd", "-cf", resolve(archive), "-C", REPOSITORY, ...files], {
    env: { ...process.env, ZSTD_NBTHREADS: "0" },
    stdio: "inherit",
  });
}

function run(set, slice, archive) {
  if (archive) execFileSync("tar", ["--zstd", "-xf", resolve(archive), "-C", REPOSITORY], { stdio: "inherit" });
  if (!existsSync(manifestPath(set))) throw new Error(`build the programs first: node scripts/app-core-tests.mjs build ${set}`);
  const { checkout, tests } = JSON.parse(readFileSync(manifestPath(set), "utf8"));
  if (checkout !== REPOSITORY) throw new Error(`these programs only run in the checkout they were built in, ${checkout}`);
  const programs = tests.map(({ path, directory }) => ({
    path,
    directory,
    names: listedTests(execFileSync(path, ["--list", "--format", "terse"], { cwd: directory, encoding: "utf8", maxBuffer: OUTPUT_LIMIT })),
  }));
  const total = programs.reduce((sum, { names }) => sum + names.length, 0);
  if (total === 0) throw new Error(`the programs of ${set} list no test`);
  const selected = sliceOf(programs, slice.index, slice.count).filter(({ names }) => names.length > 0);
  const count = selected.reduce((sum, { names }) => sum + names.length, 0);
  console.log(`${set} ${slice.index}/${slice.count}: ${count} of ${total} tests`);
  const failed = [];
  for (const { path, directory, names } of selected) {
    const program = relative(REPOSITORY, path);
    console.log(`\n     Running ${program} (${names.length} tests)`);
    const { status, signal, error } = spawnSync(path, ["--exact", ...names], { cwd: directory, stdio: "inherit" });
    if (error) throw error;
    if (status !== 0) failed.push(`${program}: ${signal ?? `exit ${status}`}`);
  }
  if (failed.length > 0) throw new Error(`tests failed in\n  ${failed.join("\n  ")}`);
}

function main(argv) {
  const at = argv.indexOf("--archive");
  const archive = at < 0 ? undefined : argv[at + 1];
  const [action, set, slice = "1/1", ...rest] = at < 0 ? argv : [...argv.slice(0, at), ...argv.slice(at + 2)];
  if (!["build", "run"].includes(action) || !set || rest.length > 0 || (at >= 0 && !archive)) {
    throw new Error("usage: app-core-tests.mjs build|run <set> [K/N] [--archive FILE]");
  }
  if (action === "build") build(set, archive);
  else run(set, parseSlice(slice), archive);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    main(process.argv.slice(2));
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
