#!/usr/bin/env node

// Linux desktop packages carry the Hmux sidecars, the Linux SSH host runtimes
// and the remote Git checkout helper. Each of them links C code compiled with
// the pinned Ghostty VT toolchain, which builds the Linux musl proofs with the
// same bytes on a Mac with Apple silicon and on Linux x86_64, and on no other
// host.
//
// `supply` runs on one of those hosts and builds all of them for both Linux
// architectures into one directory with a receipt. `stage` runs on the Linux
// packaging host at the same clean commit: it checks every digest and places
// the files where `tauri build` reads them. The sidecars are static musl
// binaries (the only Linux targets the Ghostty proof admits); they are staged
// under the GNU desktop target name that Tauri bundles for the host.
//
// A release's macOS build takes the SSH host runtimes and the checkout helper
// from this supply too (`ssh-programs`), so both apps ship one build of them
// under one id, and `check` proves each app holds the receipt's bytes.

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { buildsGhosttyProof, notBuiltHere } from "./ensure-ghostty-vt-proof.mjs";
import { takeRunArtifact } from "./lib/run-artifact.mjs";
import { withoutLocalGitOverrides } from "./lib/git-environment.mjs";
import { appHostTools, HOST_TOOLS } from "./lib/host-tools.mjs";
import {
  stageCheckoutHelperArtifact,
  supplyCheckoutHelperArtifact,
} from "./remote-git-checkout-helper-artifact.mjs";

const repositoryRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
export const LINUX_ARCHITECTURES = ["x86_64", "aarch64"];
const SIDECARS = ["hmux-runtime", "hmux"];
const RECEIPT = "receipt.json";
const HELPER = "remote-git-checkout-helper";
const muslTarget = (arch) => `${arch}-unknown-linux-musl`;
const gnuTarget = (arch) => `${arch}-unknown-linux-gnu`;
const digest = (file) => createHash("sha256").update(fs.readFileSync(file)).digest("hex");

function run(command, args, options = {}) {
  execFileSync(command, args, { stdio: "inherit", ...options });
}

function cleanCommit(root) {
  const git = (...args) => execFileSync("git", args, {
    cwd: root, env: withoutLocalGitOverrides(), encoding: "utf8",
  }).trim();
  if (git("status", "--porcelain", "--untracked-files=normal")) {
    throw new Error("Linux desktop supply requires a clean source checkout");
  }
  return git("rev-parse", "HEAD");
}

/** Regular files below `directory`, relative and sorted; links are refused. */
function listFiles(directory, prefix = "") {
  const files = [];
  for (const entry of fs.readdirSync(path.join(directory, prefix), { withFileTypes: true })) {
    const relative = path.posix.join(prefix, entry.name);
    if (entry.isDirectory()) files.push(...listFiles(directory, relative));
    else if (entry.isFile()) files.push(relative);
    else throw new Error(`Linux desktop supply holds a non-regular file: ${relative}`);
  }
  return files.sort();
}

function copyTree(source, destination) {
  fs.mkdirSync(destination, { recursive: true });
  for (const file of listFiles(source)) {
    const target = path.join(destination, file);
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.copyFileSync(path.join(source, file), target);
    fs.chmodSync(target, fs.statSync(path.join(source, file)).mode & 0o777);
  }
}

function replaceDirectory(source, destination) {
  const stage = `${destination}.stage-${process.pid}`;
  fs.rmSync(stage, { recursive: true, force: true });
  copyTree(source, stage);
  // Executables lose their mode across artifact transfers; restore it here.
  for (const file of listFiles(stage)) {
    fs.chmodSync(path.join(stage, file), file.startsWith("bin/") ? 0o755 : 0o644);
  }
  fs.rmSync(destination, { recursive: true, force: true });
  fs.renameSync(stage, destination);
}

function verifyStaticBinary(root, target, binary) {
  run("sh", [path.join(root, "scripts/verify-static-linux-binary.sh"), target, binary], { cwd: root });
}

/**
 * An SSH host files each Hmux runtime under its build id, so every binary of a
 * tree must carry the id its install.json names, never the id of the sidecar
 * build that shared its build directory.
 */
function requireOwnBuildId(tree) {
  const { buildId } = JSON.parse(fs.readFileSync(path.join(tree, "install.json"), "utf8"));
  if (typeof buildId !== "string" || !buildId) {
    throw new Error(`Linux desktop supply's ${tree} names no build id`);
  }
  for (const name of SIDECARS) {
    if (!fs.readFileSync(path.join(tree, "bin", name)).includes(buildId)) {
      throw new Error(`Linux desktop supply's ${tree} ${name} was not built with its build id ${buildId}`);
    }
  }
}

function verifyProductRuntime(root, binary) {
  run("sh", [path.join(root, "scripts/verify-hmux-product-runtime.sh"), "execute", binary], { cwd: root });
}

export function supplyLinuxDesktop({
  root = repositoryRoot,
  output,
  platform = process.platform,
  arch = process.arch,
  environment = process.env,
  execute = run,
  supplyHelper = supplyCheckoutHelperArtifact,
  verifyStatic = verifyStaticBinary,
} = {}) {
  const targets = LINUX_ARCHITECTURES.map(muslTarget);
  if (!targets.every((target) => buildsGhosttyProof({ platform, arch, target }))) {
    throw new Error(notBuiltHere({ subject: "the Linux desktop supply", platform, arch, targets }));
  }
  const sourceCommit = cleanCommit(root);
  fs.mkdirSync(output);
  // Prepare each target's Ghostty proof first: its supply builder is a host
  // tool and must not inherit the sidecar build's CARGO_BUILD_TARGET below.
  const hostEnvironment = { ...environment };
  delete hostEnvironment.CARGO_BUILD_TARGET;
  for (const linux of LINUX_ARCHITECTURES) {
    execute("node", ["scripts/ensure-ghostty-vt-proof.mjs", "--target", muslTarget(linux)], {
      cwd: root,
      env: hostEnvironment,
      stdio: ["ignore", "ignore", "inherit"],
    });
  }
  // The sidecars and the SSH trees build the same crates for each target, so
  // they share one Cargo build directory and the trees reuse what the sidecars
  // compiled. It is made for this supply and removed after it: no other run's
  // or cache's output enters these builds. Only hmux-runtime and hmux-cli read
  // a build id, and their build scripts rerun when it changes.
  const buildBase = path.resolve(root, environment.CARGO_TARGET_DIR || "hmux/target");
  fs.mkdirSync(buildBase, { recursive: true });
  const buildDirectory = fs.mkdtempSync(path.join(buildBase, "linux-supply-build-"));
  const buildEnvironment = { ...hostEnvironment, CARGO_BUILD_BUILD_DIR: buildDirectory };
  try {
    for (const linux of LINUX_ARCHITECTURES) {
      const target = muslTarget(linux);
      const directory = path.join(output, "sidecars", target);
      fs.mkdirSync(directory, { recursive: true });
      execute("sh", ["scripts/stage-hmux-runtime.sh", "release"], {
        cwd: root,
        env: {
          ...buildEnvironment,
          CARGO_BUILD_TARGET: target,
          HMUX_SKIP_TAURI_STAGE: "1",
          HMUX_STAGE_ARTIFACT_DIR: directory,
        },
      });
    }
    // An SSH host keeps each Hmux build id immutable. These trees take the id a
    // clean release build gets, `<version>+<revision>.dure`, because the macOS
    // app ships these same bytes rather than a build of its own.
    execute("sh", ["scripts/stage-hmux-remote-resources.sh", "release"], {
      cwd: root,
      env: { ...buildEnvironment, HMUX_REMOTE_TRIPLES: targets.join(" ") },
    });
  } finally {
    fs.rmSync(buildDirectory, { recursive: true, force: true });
  }
  for (const target of targets) {
    const tree = path.join(output, "hmux-remote", target);
    copyTree(path.join(root, "src-tauri/resources/hmux-remote", target), tree);
    requireOwnBuildId(tree);
  }
  const helper = supplyHelper(root);
  for (const entry of [...targets, "artifact"]) {
    copyTree(path.join(helper, entry), path.join(output, HELPER, entry));
  }
  for (const target of targets) {
    for (const name of SIDECARS) {
      verifyStatic(root, target, path.join(output, "sidecars", target, name));
      verifyStatic(root, target, path.join(output, "hmux-remote", target, "bin", name));
    }
    verifyStatic(root, target, path.join(output, HELPER, target, "dure-git-checkout-helper"));
  }
  if (cleanCommit(root) !== sourceCommit) {
    throw new Error("Linux desktop supply source changed during the build");
  }
  const files = Object.fromEntries(
    listFiles(output).map((file) => [file, digest(path.join(output, file))]),
  );
  fs.writeFileSync(
    path.join(output, RECEIPT),
    `${JSON.stringify({ schemaVersion: 1, sourceCommit, files }, null, 2)}\n`,
  );
  return output;
}

/** Check the receipt and the exact file inventory before anything is staged. */
export function readLinuxDesktopSupply(root, supply) {
  const receipt = JSON.parse(fs.readFileSync(path.join(supply, RECEIPT), "utf8"));
  if (receipt?.schemaVersion !== 1 || !/^[0-9a-f]{40}$/.test(receipt.sourceCommit ?? "")) {
    throw new Error("Linux desktop supply receipt is invalid");
  }
  if (receipt.sourceCommit !== cleanCommit(root)) {
    throw new Error("Linux desktop supply was built from another commit");
  }
  const present = listFiles(supply).filter((file) => file !== RECEIPT);
  const listed = Object.keys(receipt.files ?? {}).sort();
  if (JSON.stringify(present) !== JSON.stringify(listed)) {
    throw new Error("Linux desktop supply files differ from its receipt");
  }
  for (const file of listed) {
    if (digest(path.join(supply, file)) !== receipt.files[file]) {
      throw new Error(`Linux desktop supply digest changed: ${file}`);
    }
  }
  for (const linux of LINUX_ARCHITECTURES) {
    for (const name of SIDECARS) {
      for (const file of [`sidecars/${muslTarget(linux)}/${name}`, `hmux-remote/${muslTarget(linux)}/bin/${name}`]) {
        if (!listed.includes(file)) throw new Error(`Linux desktop supply is missing ${file}`);
      }
    }
  }
  return receipt;
}

export function stageLinuxDesktop({
  root = repositoryRoot,
  supply,
  platform = process.platform,
  arch = process.arch,
  stageHelper = stageCheckoutHelperArtifact,
  verifyStatic = verifyStaticBinary,
  verifyRuntime = verifyProductRuntime,
} = {}) {
  const linux = { x64: "x86_64", arm64: "aarch64" }[arch];
  if (platform !== "linux" || !linux) {
    throw new Error(`Linux desktop staging runs on Linux x86_64 or arm64, not ${platform} ${arch}`);
  }
  readLinuxDesktopSupply(root, supply);
  const binaries = path.join(root, "src-tauri/binaries");
  fs.mkdirSync(binaries, { recursive: true });
  for (const name of SIDECARS) {
    const source = path.join(supply, "sidecars", muslTarget(linux), name);
    const destination = path.join(binaries, `${name}-${gnuTarget(linux)}`);
    const temporary = path.join(binaries, `.${name}-${gnuTarget(linux)}.${process.pid}`);
    fs.copyFileSync(source, temporary);
    fs.chmodSync(temporary, 0o755);
    verifyStatic(root, muslTarget(linux), temporary);
    fs.renameSync(temporary, destination);
  }
  verifyRuntime(root, path.join(binaries, `hmux-runtime-${gnuTarget(linux)}`));
  placeSshPrograms(root, supply, stageHelper);
  return gnuTarget(linux);
}

// The trees an SSH host installs from either app, as the supply and the
// bundles' resource directory name them.
const SSH_PROGRAM_TREES = LINUX_ARCHITECTURES.map(muslTarget)
  .flatMap((target) => [`hmux-remote/${target}`, `${HELPER}/${target}`]);

function placeSshPrograms(root, supply, stageHelper) {
  for (const target of LINUX_ARCHITECTURES.map(muslTarget)) {
    replaceDirectory(
      path.join(supply, "hmux-remote", target),
      path.join(root, "src-tauri/resources/hmux-remote", target),
    );
  }
  stageHelper(root, path.join(supply, HELPER));
}

/** The macOS build's half of `stage`: only the Linux SSH host programs. */
export function stageLinuxSshPrograms({ root = repositoryRoot, supply, stageHelper = stageCheckoutHelperArtifact } = {}) {
  readLinuxDesktopSupply(root, supply);
  placeSshPrograms(root, supply, stageHelper);
}

/**
 * Each SSH host program tree below an app's `resources` directory holds exactly
 * the files the supply's receipt lists for it, with the same digests. An app
 * that downloads the programs (#4117) lists those digests itself.
 */
export function checkLinuxSshPrograms(supply, resources) {
  const { files } = JSON.parse(fs.readFileSync(path.join(supply, RECEIPT), "utf8"));
  const lists = appHostTools(path.join(resources, "hmux-remote"));
  if (Object.keys(lists).length > 0) {
    for (const target of LINUX_ARCHITECTURES.map(muslTarget)) {
      const manifest = `hmux-remote/${target}/install.json`;
      if (!files[manifest] || digest(path.join(resources, manifest)) !== files[manifest]) {
        throw new Error(`${manifest} differs from the Linux supply's receipt`);
      }
      for (const [name, staged] of Object.entries(HOST_TOOLS)) {
        const file = staged(target);
        if (!files[file] || lists[target]?.files[name]?.sha256 !== files[file]) {
          throw new Error(`the app lists another ${file} than the Linux supply's receipt`);
        }
      }
    }
    return SSH_PROGRAM_TREES;
  }
  for (const tree of SSH_PROGRAM_TREES) {
    const listed = Object.keys(files).filter((file) => file.startsWith(`${tree}/`));
    if (listed.length === 0) throw new Error(`the Linux supply's receipt lists nothing in ${tree}`);
    const directory = path.join(resources, tree);
    const present = fs.existsSync(directory) ? listFiles(directory).map((file) => `${tree}/${file}`) : [];
    if (JSON.stringify(present) !== JSON.stringify(listed.sort())) {
      throw new Error(`${tree} holds other files than the Linux supply's receipt lists`);
    }
    for (const file of listed) {
      if (digest(path.join(resources, file)) !== files[file]) {
        throw new Error(`${file} differs from the Linux supply's receipt`);
      }
    }
  }
  return SSH_PROGRAM_TREES;
}

export const SUPPLY_JOB = /(?:^|\/ )Hmux for Linux$/u;

export async function takeRunSupply({
  unpack = (archive, output) => run("tar", ["-C", output, "-xzf", archive]),
  ...options
}) {
  const archive = await takeRunArtifact({ ...options, jobName: SUPPLY_JOB });
  fs.mkdirSync(options.directory);
  unpack(path.join(archive, "linux-supply.tar.gz"), options.directory);
  return options.directory;
}

/**
 * The SSH lane's Linux half. With `DURE_LINUX_SUPPLY_ARTIFACT` set (a release
 * that builds the Linux packages), it takes the programs from that artifact of
 * this run into `DURE_LINUX_SUPPLY_DIR`; otherwise it builds them here.
 */
export async function stageSshPrograms({
  root = repositoryRoot,
  environment = process.env,
  execute = run,
  take = takeRunSupply,
  stage = stageLinuxSshPrograms,
} = {}) {
  const name = environment.DURE_LINUX_SUPPLY_ARTIFACT;
  if (!name) {
    execute("sh", ["scripts/stage-hmux-remote-resources.sh", "release"], { cwd: root, env: environment });
    execute("sh", ["scripts/stage-remote-git-checkout-helper.sh"], { cwd: root, env: environment });
    return "built";
  }
  const directory = environment.DURE_LINUX_SUPPLY_DIR;
  if (!directory || !path.isAbsolute(directory)) {
    throw new Error("DURE_LINUX_SUPPLY_DIR must name the absolute directory the Linux supply goes to");
  }
  await take({ name, directory, environment });
  stage({ root, supply: directory });
  return "taken";
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  try {
    const [command, directory, ...extra] = process.argv.slice(2);
    const usage = {
      supply: 1,
      stage: 1,
      "ssh-programs": 0,
      check: 2,
    };
    if (usage[command] === undefined || [directory, ...extra].filter(Boolean).length !== usage[command]) {
      throw new Error(
        "usage: linux-desktop-supply.mjs supply <new-output-directory> (macOS ARM64 or Linux x86_64) | stage <supply-directory> (Linux) | ssh-programs | check <supply-directory> <resources-directory>",
      );
    }
    if (command === "supply") {
      console.log(supplyLinuxDesktop({ output: path.resolve(directory) }));
    } else if (command === "stage") {
      console.log(`Staged Linux desktop supply for ${stageLinuxDesktop({ supply: path.resolve(directory) })}`);
    } else if (command === "ssh-programs") {
      console.log(`Linux SSH host programs ${await stageSshPrograms()}`);
    } else {
      const trees = checkLinuxSshPrograms(path.resolve(directory), path.resolve(extra[0]));
      console.log(`${trees.join(", ")} hold the Linux supply's bytes`);
    }
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
