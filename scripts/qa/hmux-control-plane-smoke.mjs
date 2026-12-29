// Runs the on-demand tests of the backend's libraries, those marked
// `#[ignore]`, on the product Hmux, in a home of their own. Through
// scripts/run-hmux-tests.mjs:
//
//   hmux-control-plane-smoke.mjs <part of a test name>   the tests it matches
//   hmux-control-plane-smoke.mjs --all                   every one the nightly
//     can run, of all that lib/on-demand-backend-tests.mjs covers. Linux only:
//     on a Mac one of them opens the system's own prompt.
import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, statSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { isAbsolute, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { runWithBuildStorage } from "../run-with-build-storage.mjs";
import { hmuxTestBinaries, linuxTestRunnerVariable } from "../run-hmux-tests.mjs";
import { builtPrograms, listedTests } from "../lib/cargo-tests.mjs";
import { CONTROL_PLANE_LIBRARIES, LIBRARIES, PROVIDER_TESTS, selectOnDemandTests, TEST_FILES } from "./lib/on-demand-backend-tests.mjs";

const test = process.argv[2];
if (!test || !process.env.DURE_HMUX_TEST_STATE_ROOT) {
  throw new Error("Select a control-plane smoke through scripts/run-hmux-tests.mjs");
}
const all = test === "--all";
if (all && process.platform !== "linux") throw new Error("--all runs on Linux only");
if (all && process.env.DURE_QA_CONTROL_PLANE_TEST_BINARY) throw new Error("--all builds the test programs itself");
const root = fileURLToPath(new URL("../../", import.meta.url));
const toolchain = spawnSync("rustc", ["-vV"], { encoding: "utf8" });
if (toolchain.status !== 0) throw new Error("Rust toolchain is unavailable");
const host = toolchain.stdout.match(/^host: (.+)$/m)?.[1];
const triple = process.env.CARGO_BUILD_TARGET ?? host;
if (!triple) throw new Error("Rust target is unavailable");
const suppliedCli = process.env.DURE_QA_HMUX_BIN;
const suppliedRuntime = process.env.DURE_QA_HMUX_RUNTIME;
const suppliedTest = process.env.DURE_QA_CONTROL_PLANE_TEST_BINARY;
if (suppliedTest && (!isAbsolute(suppliedTest) || !statSync(suppliedTest).isFile())) {
  throw new Error("DURE_QA_CONTROL_PLANE_TEST_BINARY must name an exact existing test artifact");
}
if (Boolean(suppliedCli) !== Boolean(suppliedRuntime)) {
  throw new Error("Provide both DURE_QA_HMUX_BIN and DURE_QA_HMUX_RUNTIME, or neither");
}
const { hmuxCli, hmuxRuntime } = hmuxTestBinaries(process.env);
const fixtureHome = mkdtempSync(join(tmpdir(), "dure-control-plane-qa-home-"));
const discoveryRoot = join(fixtureHome, "discovery");
mkdirSync(discoveryRoot, { mode: 0o700 });

function run(kind, args, environment = process.env) {
  const status = runWithBuildStorage([kind, "--", ...args], {
    cwd: root,
    environment,
  });
  if (status !== 0) throw new Error(`Control-plane smoke exited with ${status}`);
}

if (!suppliedCli) {
  run("qa", ["sh", "scripts/build-hmux-product-runtime.sh", triple, "--", "cargo", "build", "--locked",
    "--manifest-path", "hmux/Cargo.toml", "--package", "hmux-cli", "--package", "hmux-runtime"]);
}
const buildSlot = [process.execPath, join(root, "scripts/lib/native-build-slot.mjs"), "--"];
// All in one command, so that they share one build.
const backend = ["--locked", "--manifest-path", "crates/dure-app/Cargo.toml",
  ...(all ? LIBRARIES : CONTROL_PLANE_LIBRARIES).flatMap((library) => ["--package", library])];
const testCommand = suppliedTest
  ? [suppliedTest]
  : [...buildSlot, "cargo", "test", ...backend, "--lib", ...(all ? TEST_FILES.flatMap((file) => ["--test", file]) : [])];
const environment = {
  ...process.env,
  CARGO_HOME: process.env.CARGO_HOME ?? join(homedir(), ".cargo"),
  RUSTUP_HOME: process.env.RUSTUP_HOME ?? join(homedir(), ".rustup"),
  HOME: fixtureHome,
  DURE_HOME: join(fixtureHome, "dure"),
  HMUX_DISCOVERY_ROOT: discoveryRoot,
  DURE_QA_HMUX_BIN: hmuxCli,
  DURE_QA_HMUX_RUNTIME: hmuxRuntime,
};

if (all) runAll();
else run("cli", [...testCommand, test, ...(suppliedTest ? [] : ["--"]), "--ignored", "--nocapture"], environment);

/** Everything any of the tests starts, built, then the tests. */
function runAll() {
  // On Linux only the static target links the terminal core. The backend is
  // built and tested for the machine itself, as every other test of it is.
  const native = { ...environment };
  delete native.CARGO_BUILD_TARGET;
  const guarded = linuxTestRunnerVariable({ buildTarget: process.env.CARGO_BUILD_TARGET });
  native[linuxTestRunnerVariable()] = process.env[guarded];
  const claudeDriver = "crates/dure-app/control-plane/provider-drivers/claude";
  run("cli", ["corepack", "pnpm", "--dir", claudeDriver, "install", "--frozen-lockfile", "--ignore-scripts"]);
  run("cli", [...buildSlot, "cargo", "build", ...backend, "--bin", "dure-control-plane",
    "--bin", "dure-claude-process-relay", "--example", "codex_app_server_fixture"], native);
  const programs = resolve(root, process.env.CARGO_TARGET_DIR ?? "crates/dure-app/target", "debug");
  Object.assign(native, {
    DURE_NODE_BIN: process.execPath,
    DURE_HMUX_RUNTIME_BIN: hmuxRuntime,
    DURE_CLAUDE_PROCESS_RELAY_BIN: join(programs, "dure-claude-process-relay"),
    DURE_QA_CONTROL_PLANE_BIN: join(programs, "dure-control-plane"),
    DURE_CODEX_APP_SERVER_FIXTURE_BIN: join(programs, "examples/codex_app_server_fixture"),
  });
  run("cli", [...testCommand, "--no-run"], native);
  const printed = ([program, ...args]) => execFileSync(program, args, {
    cwd: root, encoding: "utf8", env: native, maxBuffer: 16 * 1024 * 1024, stdio: ["ignore", "pipe", "inherit"],
  });
  native.DURE_QA_CONTROL_PLANE_TEST_BINARY = builtPrograms(printed([...testCommand, "--no-run", "--message-format=json"]))
    .find((built) => built.target.name === "dure_control_plane").executable;
  const list = ["--ignored", "--list", "--format", "terse"];
  const listed = listedTests(printed([...testCommand, "--", ...list]));
  const controlPlane = listedTests(printed([native.DURE_QA_CONTROL_PLANE_TEST_BINARY, ...list]));
  const selected = selectOnDemandTests(listed, controlPlane);
  console.log(`on-demand backend tests: ${selected.length} of ${listed.length}`);
  const failed = [];
  for (const tests of [
    [...testCommand, "--no-fail-fast", "--", "--ignored", "--exact", "--test-threads=3", ...selected],
    // Two files of Claude's driver have tests that skip themselves without the built relay.
    [process.execPath, "--test", `${claudeDriver}/relay-spawned-process.test.mjs`, `${claudeDriver}/shared-sdk-host-relay.test.mjs`],
    ...Object.values(PROVIDER_TESTS).map((script) => [process.execPath, script]),
  ]) {
    try {
      run("cli", tests, native);
    } catch (error) {
      failed.push(error);
    }
  }
  if (failed.length > 0) throw failed[0];
}
