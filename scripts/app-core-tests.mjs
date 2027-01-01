#!/usr/bin/env node
// Builds the app core's test programs once, and runs slices of their tests:
//
//   node scripts/app-core-tests.mjs build <set> [--archive FILE]
//   node scripts/app-core-tests.mjs run <set> [K/N] [--archive FILE]
//
//   node scripts/app-core-tests.mjs library
//   node scripts/app-core-tests.mjs windows [nextest arguments]
//
// The service and workflow sets together run `pnpm app:verify:library`. Compiling the control plane takes
// longer than its tests, so CI compiles each set in one job and runs the slices in
// others (#4359). A slice takes every Nth test of the set, so that the slices are
// together always every test, a new one included. Each program runs its part of a
// slice in one process, as under `cargo test`: the tests share locks in memory that
// keep them from starting backends or asking Hmux at the same time.
import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { builtPrograms, listedTests } from "./lib/cargo-tests.mjs";
import { LIBRARY_PARTS, testsInPart, workflowPrefixes } from "./lib/control-plane-tests.mjs";

const REPOSITORY = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const OUTPUT_LIMIT = 1024 * 1024 * 1024;

const BACKEND = ["--locked", "--manifest-path", "crates/dure-app/Cargo.toml", "-p", "dure-control-plane"];

/** The same Cargo commands for a local run and CI's build jobs. */
export function testCommands(scripts, set) {
  if (LIBRARY_PARTS.includes(set)) return [["test", ...BACKEND, "--lib", "--features", `test-${set}`]];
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

/** What these programs are for: `tests` to run, each in its package's directory,
 * and `started` by tests, through the path compiled into them. Sorted, because
 * Cargo names them in the order it finished them. */
export function sortPrograms(programs) {
  const paths = (test) => [...new Set(programs.filter(({ profile }) => profile.test === test).map(({ executable }) => executable))].sort();
  const directories = new Map(programs.map((program) => [program.executable, dirname(program.manifest_path)]));
  return { tests: paths(true).map((path) => ({ path, directory: directories.get(path) })), started: paths(false) };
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
  const built = [];
  for (const { programs, docs } of testCommands(scripts, set).map(buildSteps)) {
    if (programs) built.push(...builtPrograms(cargo(programs, { encoding: "utf8", maxBuffer: OUTPUT_LIMIT, stdio: ["ignore", "pipe", "inherit"] })));
    if (docs) cargo(docs, { stdio: "inherit" });
  }
  const { tests, started } = sortPrograms(built);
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
  const programs = tests.map(({ path, directory }) => {
    const names = listedTests(execFileSync(path, ["--list", "--format", "terse"], { cwd: directory, encoding: "utf8", maxBuffer: OUTPUT_LIMIT }));
    return { path, directory, names: LIBRARY_PARTS.includes(set) ? testsInPart(names, set) : names };
  });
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

// Local runs keep Cargo's target runner and use short module filters so the
// names of several thousand tests fit even on a Windows command line.
function library() {
  const prefixes = workflowPrefixes();
  for (const part of LIBRARY_PARTS) {
    const [args] = testCommands({}, part);
    const filters = part === "workflow" ? prefixes : prefixes.flatMap((prefix) => ["--skip", prefix]);
    cargo([...args, "--", ...filters], { stdio: "inherit" });
  }
}

// Nextest takes the union of -E expressions. Intersect that union with the
// second part, leaving name filters and arguments after -- alone.
function workflowArguments(args) {
  const scope = `test(/^(?:${workflowPrefixes().join("|")})/)`;
  const filters = [];
  const rest = [];
  for (let i = 0; i < args.length; i++) {
    const arg = args[i];
    if (arg === "--") {
      rest.push(...args.slice(i));
      break;
    }
    if (arg === "-E" || arg === "--filterset" || arg === "--filter-expr") {
      filters.push(args[++i]);
    } else if (/^(-E.|--filter(set|-expr)=)/.test(arg)) {
      filters.push(arg.replace(/^(-E=?|--filter(set|-expr)=)/, ""));
    } else if (arg !== "--lib" && arg !== "--bins") {
      rest.push(arg);
    }
  }
  const expression = filters.length ? `${scope} & ((${filters.join(") | (")}))` : scope;
  return ["--lib", "--features", "test-workflow", "-E", expression, ...rest];
}

export function windowsCommands(args) {
  const run = ["nextest", "run", ...BACKEND];
  const packages = ["dure-provider-runtime", "dure-provider-profile", "dure-provider-adapter", "dure-phone-hub", "dure-app"];
  const backend = [...run, ...packages.flatMap((name) => ["-p", name])];
  if (!args.includes("--lib") && args.some((arg) => ["--bins", "--bin", "--test"].includes(arg))) {
    return [[...backend, ...args]];
  }
  return [
    [...backend, "--features", "dure-control-plane/test-service", ...args],
    [...run, ...workflowArguments(args)],
  ];
}

export function runWindows(args, execute = cargo) {
  let ran = false;
  let failure;
  for (const command of windowsCommands(args)) {
    try {
      execute(command, { stdio: "inherit" });
      ran = true;
    } catch (error) {
      // A name can match only one part. Keep nextest's failure for no match anywhere.
      if (error.status !== 4) failure ??= error;
    }
  }
  // Print both parts' results even when the first failed.
  if (failure) throw failure;
  if (!ran) throw new Error("No backend tests matched");
}

function main(argv) {
  if (argv[0] === "windows") return runWindows(argv.slice(1));
  if (argv[0] === "library" && argv.length === 1) return library();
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
