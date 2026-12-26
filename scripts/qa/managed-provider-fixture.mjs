import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

export async function run(executable, arguments_, options = {}) {
  const child = spawn(executable, arguments_, { stdio: ["ignore", "pipe", "inherit"], ...options });
  let output = "";
  child.stdout.on("data", (chunk) => { output += chunk; });
  const code = await new Promise((resolve, reject) => {
    child.once("error", reject);
    child.once("close", resolve);
  });
  assert.equal(code, 0, `${path.basename(executable)} failed:\n${output}`);
  return output;
}

export async function cargoArtifacts(arguments_, { kind = "cli" } = {}) {
  const output = await run(process.execPath, ["scripts/run-with-build-storage.mjs", kind, "--", "cargo", ...arguments_, "--message-format=json"]);
  return builtPrograms(output);
}

/** The programs in what cargo prints with `--message-format=json`. */
export function builtPrograms(output) {
  return output.split("\n").flatMap((line) => {
    try { return [JSON.parse(line)]; } catch { return []; }
  }).filter((event) => event.reason === "compiler-artifact" && event.executable);
}

export async function cargoArtifact(arguments_, targetName, options) {
  const artifacts = (await cargoArtifacts(arguments_, options))
    .filter((event) => event.target.name === targetName);
  assert(artifacts.length, `Cargo did not publish ${targetName}`);
  return artifacts.at(-1).executable;
}

/**
 * The provider's program that `variable` names, or `release` from npm, such as
 * `name@1.2.3`, installed below `root`. None of its install scripts run.
 */
export async function providerProgram(variable, { release, program, root }) {
  if (process.env[variable]) return fs.realpathSync(process.env[variable]);
  const folder = path.join(root, "provider");
  fs.mkdirSync(folder, { mode: 0o700 });
  await run("npm", ["install", "--prefix", folder, "--ignore-scripts", "--no-audit", "--no-fund", release]);
  return fs.realpathSync(path.join(folder, "node_modules", program));
}

/** The control plane and its library's test program: those the environment names, or built here. */
export async function controlPlanePrograms() {
  const backend = ["--locked", "--manifest-path", "crates/dure-app/Cargo.toml", "--package", "dure-control-plane"];
  return {
    test: process.env.DURE_QA_CONTROL_PLANE_TEST_BINARY
      ?? await cargoArtifact(["test", ...backend, "--lib", "--no-run"], "dure_control_plane"),
    controlPlane: process.env.DURE_QA_CONTROL_PLANE_BIN
      ?? await cargoArtifact(["build", ...backend, "--bin", "dure-control-plane"], "dure-control-plane"),
  };
}
