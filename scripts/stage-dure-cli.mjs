#!/usr/bin/env node

import { execFileSync } from "node:child_process";
import {
  existsSync, mkdirSync, mkdtempSync, renameSync, rmSync,
} from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { buildLinuxBackend } from "./build-linux-backend.mjs";
import { dureCliBundleEnvironment } from "./lib/dure-cli-bundle-environment.mjs";
import { packagedNodeProblem } from "./lib/packaged-node.mjs";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const revision = execFileSync("git", ["rev-parse", "HEAD"], { cwd: root, encoding: "utf8" }).trim();
execFileSync("git", ["diff", "--quiet", "HEAD"], { cwd: root });
const untrackedPayload = execFileSync("git", [
  "ls-files", "--others", "--exclude-standard", "--", "cli",
  "orchestration/integration", "crates/dure-app/control-plane/provider-drivers/claude",
], { cwd: root, encoding: "utf8" });
if (untrackedPayload.trim()) throw new Error("Dure packaging requires tracked payload sources");
const host = execFileSync("rustc", ["-vV"], { encoding: "utf8" }).match(/^host: (.+)$/m)?.[1];
const target = process.env.CARGO_BUILD_TARGET || host;
const nativeTargets = { darwin: /-apple-darwin$/, linux: /^(?:x86_64|aarch64)-unknown-linux-gnu$/ };
if (!nativeTargets[process.platform]?.test(target) || target !== host) {
  throw new Error("packaged Dure CLI staging requires a native macOS or Linux (x86_64, aarch64) target");
}
const nodeProblem = packagedNodeProblem(root);
if (nodeProblem) throw new Error(nodeProblem);
const resources = join(root, "src-tauri", "resources");
mkdirSync(resources, { recursive: true });
const temporary = mkdtempSync(join(resources, ".dure-cli-stage-"));
const destination = join(resources, "dure-cli");
try {
  // The Linux backend also runs on servers older than this computer.
  const backend = process.platform === "linux" ? join(temporary, "backend") : undefined;
  if (backend) await buildLinuxBackend({ output: backend, root });
  execFileSync(process.execPath, [
    join(root, "scripts", "install-dure-cli.mjs"), "--bundle", join(temporary, "payload"),
  ], {
    cwd: root,
    stdio: "inherit",
    env: dureCliBundleEnvironment({ environment: process.env, root, revision, target, backend }),
  });
  // Only this generated resource directory belongs to this staging operation.
  if (existsSync(destination)) rmSync(destination, { recursive: true });
  renameSync(join(temporary, "payload"), destination);
} finally {
  rmSync(temporary, { recursive: true, force: true });
}
