#!/usr/bin/env node

// Splits the macOS release's three Rust workspaces across parallel hosted
// macos-15 jobs while keeping all signing credentials strictly inside `build`
// (#5257, #2866):
//
//   supply-hmux <new-output-dir>     unsigned macOS Hmux sidecars and SSH host
//                                    runtime tree (+ Linux SSH trees when
//                                    DURE_INCLUDE_LINUX_SSH_PROGRAMS=true)
//   supply-backend <new-output-dir>  unsigned dure-control-plane,
//                                    dure-claude-process-relay, macOS
//                                    dure-git-checkout-helper, and
//                                    dure-dictation-microphone (+ Linux
//                                    checkout helpers when
//                                    DURE_INCLUDE_LINUX_SSH_PROGRAMS=true)
//   stage-hmux-sidecars              inside `build` before frontend/Rust
//                                    compilation and before importing signing
//                                    secrets: fetches macos-hmux, verifies its
//                                    receipt, stages the sidecars, and records
//                                    the backend runtime fingerprint in
//                                    sidecar-stage.json so `dist/` and `dure`
//                                    compile once with the real fingerprint.
//   stage                            inside the protected signing step of
//                                    `build`: reuses verified macos-hmux (or
//                                    fetches it if absent), concurrently
//                                    fetches macos-backend (and linux-supply
//                                    when enabled), verifies every receipt and
//                                    SHA-256 digest, stages and signs every
//                                    executable with APPLE_SIGNING_IDENTITY,
//                                    and asserts the runtime fingerprint did
//                                    not drift before `tauri bundle`.

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { packHostTools } from "./host-tools.mjs";
import { computeBackendRuntimeFingerprint } from "./lib/backend-runtime-fingerprint.mjs";
import { withoutLocalGitOverrides } from "./lib/git-environment.mjs";
import {
  buildsDictationHelper,
  HELPER_IDENTIFIER,
  HELPER_NAME,
  HELPER_PROGRAM,
} from "./lib/macos-dictation-helper.mjs";
import { signMacosExecutables } from "./lib/macos-executable-signing.mjs";
import { developerIdTeam } from "./lib/macos-signing-readiness.mjs";
import { packagedNodeProblem } from "./lib/packaged-node.mjs";
import { takeRunArtifact } from "./lib/run-artifact.mjs";
import { stageLinuxSshPrograms, takeRunSupply } from "./linux-desktop-supply.mjs";
import {
  stageCheckoutHelperArtifact,
  supplyCheckoutHelperArtifact,
} from "./remote-git-checkout-helper-artifact.mjs";

export const MACOS_TARGET = "aarch64-apple-darwin";
export const LINUX_TARGETS = Object.freeze([
  "x86_64-unknown-linux-musl",
  "aarch64-unknown-linux-musl",
]);
export const MACOS_HMUX_JOB = /^macos-hmux$/u;
export const MACOS_BACKEND_JOB = /^macos-backend$/u;

const SIDECARS = Object.freeze(["hmux-runtime", "hmux"]);
const BACKEND_BINARIES = Object.freeze([
  "dure-control-plane",
  "dure-claude-process-relay",
  "dure-git-checkout-helper",
]);
const CHECKOUT_HELPER_DIR = "remote-git-checkout-helper";
const RECEIPT = "receipt.json";
const SIDECAR_STAGE_RECORD = "sidecar-stage.json";
const DEFAULT_MACOS_DEPLOYMENT_TARGET = "11.0";

const digest = (file) => createHash("sha256").update(fs.readFileSync(file)).digest("hex");

function run(command, args, options = {}) {
  execFileSync(command, args, { stdio: "inherit", ...options });
}

function cleanCommit(root) {
  const git = (...args) =>
    execFileSync("git", args, {
      cwd: root,
      env: withoutLocalGitOverrides(),
      encoding: "utf8",
    }).trim();
  if (git("status", "--porcelain", "--untracked-files=normal")) {
    throw new Error("macOS release assembly requires a clean source checkout");
  }
  return git("rev-parse", "HEAD");
}

function requireCleanCliPayloadSources(root) {
  const untracked = execFileSync(
    "git",
    [
      "ls-files",
      "--others",
      "--exclude-standard",
      "--",
      "cli",
      "orchestration/integration",
      "crates/dure-app/control-plane/provider-drivers/claude",
    ],
    { cwd: root, env: withoutLocalGitOverrides(), encoding: "utf8" },
  );
  if (untracked.trim()) {
    throw new Error("Dure packaging requires tracked payload sources");
  }
}

function requireAppleSiliconMac(platform, arch, subject) {
  if (platform !== "darwin" || arch !== "arm64") {
    throw new Error(`${subject} requires Apple Silicon macOS, not ${platform} ${arch}`);
  }
}

/** Regular files below `directory`, relative and sorted; links are refused. */
function listFiles(directory, prefix = "") {
  const files = [];
  for (const entry of fs.readdirSync(path.join(directory, prefix), { withFileTypes: true })) {
    const relative = path.posix.join(prefix, entry.name);
    if (entry.isDirectory()) files.push(...listFiles(directory, relative));
    else if (entry.isFile()) files.push(relative);
    else throw new Error(`macOS release artifact holds a non-regular file: ${relative}`);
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

function replaceHmuxRemoteTree(source, destination) {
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

function requireOwnBuildId(tree) {
  const { buildId } = JSON.parse(fs.readFileSync(path.join(tree, "install.json"), "utf8"));
  if (typeof buildId !== "string" || !buildId) {
    throw new Error(`macOS release artifact's ${tree} names no build id`);
  }
  for (const name of SIDECARS) {
    if (!fs.readFileSync(path.join(tree, "bin", name)).includes(buildId)) {
      throw new Error(`macOS release artifact's ${tree} ${name} was not built with its build id ${buildId}`);
    }
  }
}

function macosDeploymentTarget(root) {
  const configPath = path.join(root, "src-tauri/tauri.macos.conf.json");
  if (!fs.existsSync(configPath)) return DEFAULT_MACOS_DEPLOYMENT_TARGET;
  const config = JSON.parse(fs.readFileSync(configPath, "utf8"));
  return config?.bundle?.macOS?.minimumSystemVersion || DEFAULT_MACOS_DEPLOYMENT_TARGET;
}

function unsignedBuildEnvironment(root, environment) {
  const env = {
    ...environment,
    MACOSX_DEPLOYMENT_TARGET: environment.MACOSX_DEPLOYMENT_TARGET || macosDeploymentTarget(root),
  };
  delete env.CARGO_BUILD_TARGET;
  delete env.APPLE_SIGNING_IDENTITY;
  return env;
}

function verifyStaticBinary(root, target, binary) {
  run("sh", [path.join(root, "scripts/verify-static-linux-binary.sh"), target, binary], { cwd: root });
}

function verifyProductRuntime(root, binary) {
  run("sh", [path.join(root, "scripts/verify-hmux-product-runtime.sh"), "execute", binary], { cwd: root });
}

/**
 * Builds unsigned macOS Hmux sidecars and SSH host runtime trees into a fresh
 * `output` directory with a SHA-256 receipt.
 */
export function supplyMacosHmux({
  root = process.cwd(),
  output,
  platform = process.platform,
  arch = process.arch,
  environment = process.env,
  includeLinuxSshPrograms = environment.DURE_INCLUDE_LINUX_SSH_PROGRAMS === "true",
  execute = run,
  verifyStatic = verifyStaticBinary,
} = {}) {
  requireAppleSiliconMac(platform, arch, "macOS Hmux supply");
  const sourceCommit = cleanCommit(root);
  fs.mkdirSync(output);

  const buildEnv = unsignedBuildEnvironment(root, environment);
  const sidecarsDir = path.join(output, "sidecars", MACOS_TARGET);
  fs.mkdirSync(sidecarsDir, { recursive: true });
  execute("sh", ["scripts/stage-hmux-runtime.sh", "release"], {
    cwd: root,
    env: {
      ...buildEnv,
      HMUX_SKIP_TAURI_STAGE: "1",
      HMUX_STAGE_ARTIFACT_DIR: sidecarsDir,
    },
  });

  const triples = includeLinuxSshPrograms ? [MACOS_TARGET, ...LINUX_TARGETS] : [MACOS_TARGET];
  execute("sh", ["scripts/stage-hmux-remote-resources.sh", "release"], {
    cwd: root,
    env: { ...buildEnv, HMUX_REMOTE_TRIPLES: triples.join(" ") },
  });

  for (const triple of triples) {
    const tree = path.join(output, "hmux-remote", triple);
    copyTree(path.join(root, "src-tauri/resources/hmux-remote", triple), tree);
    requireOwnBuildId(tree);
    if (triple !== MACOS_TARGET) {
      for (const name of SIDECARS) verifyStatic(root, triple, path.join(tree, "bin", name));
    }
  }

  if (cleanCommit(root) !== sourceCommit) {
    throw new Error("macOS Hmux supply source changed during the build");
  }
  const files = Object.fromEntries(listFiles(output).map((file) => [file, digest(path.join(output, file))]));
  fs.writeFileSync(
    path.join(output, RECEIPT),
    `${JSON.stringify({ schemaVersion: 1, kind: "macos-hmux", sourceCommit, includeLinuxSshPrograms, files }, null, 2)}\n`,
  );
  return output;
}

/**
 * Builds unsigned `crates/dure-app` macOS binaries (`dure-control-plane`,
 * `dure-claude-process-relay`, `dure-git-checkout-helper`, and
 * `dure-dictation-microphone`) into a fresh `output` directory with a SHA-256
 * receipt.
 */
export function supplyMacosBackend({
  root = process.cwd(),
  output,
  platform = process.platform,
  arch = process.arch,
  environment = process.env,
  includeLinuxSshPrograms = environment.DURE_INCLUDE_LINUX_SSH_PROGRAMS === "true",
  execute = run,
  supplyHelper = supplyCheckoutHelperArtifact,
  hasDictationHelper = buildsDictationHelper,
} = {}) {
  requireAppleSiliconMac(platform, arch, "macOS backend supply");
  const sourceCommit = cleanCommit(root);
  fs.mkdirSync(output);

  const buildEnv = unsignedBuildEnvironment(root, environment);
  const targetRoot = buildEnv.CARGO_TARGET_DIR
    ? path.resolve(root, buildEnv.CARGO_TARGET_DIR)
    : path.join(root, "crates/dure-app/target");
  const releaseDir = path.join(targetRoot, "release");

  // Build dure-control-plane, dure-claude-process-relay, and macOS
  // dure-git-checkout-helper in one Cargo invocation so shared crates
  // (sqlx, tokio, dure-app-sqlite, dure-session-runtime, hmux-client) compile
  // once with unified features (#5257, #5256).
  execute(
    "cargo",
    [
      "build",
      "--release",
      "--locked",
      "--manifest-path",
      "crates/dure-app/Cargo.toml",
      "--package",
      "dure-control-plane",
      "--package",
      "dure-session-runtime",
    ],
    { cwd: root, env: buildEnv },
  );

  const backendDir = path.join(output, "backend");
  fs.mkdirSync(backendDir, { recursive: true });
  for (const name of BACKEND_BINARIES) {
    const destination = path.join(backendDir, name);
    fs.copyFileSync(path.join(releaseDir, name), destination);
    fs.chmodSync(destination, 0o755);
  }

  const dictationHelper = Boolean(hasDictationHelper(root));
  if (dictationHelper) {
    execute(
      "cargo",
      [
        "build",
        "--release",
        "--locked",
        "--manifest-path",
        "crates/dure-app/Cargo.toml",
        "--package",
        "dure-dictation",
        "--bin",
        HELPER_PROGRAM,
        "--features",
        "helper-program",
      ],
      { cwd: root, env: { ...buildEnv, DURE_DICTATION_CHECKOUT: root } },
    );
    const dictationDir = path.join(output, "dictation");
    fs.mkdirSync(dictationDir, { recursive: true });
    const destination = path.join(dictationDir, HELPER_PROGRAM);
    fs.copyFileSync(path.join(releaseDir, HELPER_PROGRAM), destination);
    fs.chmodSync(destination, 0o755);
  }

  if (includeLinuxSshPrograms) {
    const helper = supplyHelper(root);
    for (const entry of [...LINUX_TARGETS, "artifact"]) {
      copyTree(path.join(helper, entry), path.join(output, CHECKOUT_HELPER_DIR, entry));
    }
  }

  if (cleanCommit(root) !== sourceCommit) {
    throw new Error("macOS backend supply source changed during the build");
  }
  const files = Object.fromEntries(listFiles(output).map((file) => [file, digest(path.join(output, file))]));
  fs.writeFileSync(
    path.join(output, RECEIPT),
    `${JSON.stringify(
      { schemaVersion: 1, kind: "macos-backend", sourceCommit, dictationHelper, includeLinuxSshPrograms, files },
      null,
      2,
    )}\n`,
  );
  return output;
}

/** Verifies an unsigned macOS build artifact's receipt, commit, inventory, and digests. */
export function readMacosArtifactReceipt(root, directory, expectedKind) {
  const receipt = JSON.parse(fs.readFileSync(path.join(directory, RECEIPT), "utf8"));
  if (
    receipt?.schemaVersion !== 1 ||
    receipt.kind !== expectedKind ||
    !/^[0-9a-f]{40}$/.test(receipt.sourceCommit ?? "") ||
    typeof receipt.includeLinuxSshPrograms !== "boolean"
  ) {
    throw new Error(`${expectedKind} artifact receipt is invalid`);
  }
  if (receipt.sourceCommit !== cleanCommit(root)) {
    throw new Error(`${expectedKind} artifact was built from another commit`);
  }
  const present = listFiles(directory).filter((file) => file !== RECEIPT);
  const listed = Object.keys(receipt.files ?? {}).sort();
  if (JSON.stringify(present) !== JSON.stringify(listed)) {
    throw new Error(`${expectedKind} artifact files differ from its receipt`);
  }
  for (const file of listed) {
    if (digest(path.join(directory, file)) !== receipt.files[file]) {
      throw new Error(`${expectedKind} artifact digest changed: ${file}`);
    }
  }
  if (expectedKind === "macos-hmux") {
    const triples = receipt.includeLinuxSshPrograms ? [MACOS_TARGET, ...LINUX_TARGETS] : [MACOS_TARGET];
    const required = [
      ...SIDECARS.map((name) => `sidecars/${MACOS_TARGET}/${name}`),
      ...triples.flatMap((triple) => [
        `hmux-remote/${triple}/install.json`,
        ...SIDECARS.map((name) => `hmux-remote/${triple}/bin/${name}`),
      ]),
    ];
    for (const file of required) {
      if (!listed.includes(file)) throw new Error(`${expectedKind} artifact is missing ${file}`);
    }
  } else if (expectedKind === "macos-backend") {
    if (typeof receipt.dictationHelper !== "boolean") {
      throw new Error(`${expectedKind} artifact receipt is missing dictationHelper flag`);
    }
    const required = [
      ...BACKEND_BINARIES.map((name) => `backend/${name}`),
      ...(receipt.dictationHelper ? [`dictation/${HELPER_PROGRAM}`] : []),
      ...(receipt.includeLinuxSshPrograms
        ? [
            ...LINUX_TARGETS.map((triple) => `${CHECKOUT_HELPER_DIR}/${triple}/dure-git-checkout-helper`),
            `${CHECKOUT_HELPER_DIR}/artifact/checkout-helper.json`,
          ]
        : []),
    ];
    for (const file of required) {
      if (!listed.includes(file)) throw new Error(`${expectedKind} artifact is missing ${file}`);
    }
  }
  return receipt;
}

export async function takeMacosArtifact({
  archiveFile,
  unpack = (archive, output) => run("tar", ["-C", output, "-xzf", archive]),
  pollMs = 15_000,
  timeoutMs = 150 * 60_000,
  ...options
}) {
  const archive = await takeRunArtifact({ pollMs, timeoutMs, ...options });
  fs.mkdirSync(options.directory);
  unpack(path.join(archive, archiveFile), options.directory);
  return options.directory;
}

function stagePrebuiltDureCli({ root, sourceCommit, backendDir, identity, environment, execute }) {
  const controlPlaneBin = path.join(backendDir, "backend", "dure-control-plane");
  const claudeRelayBin = path.join(backendDir, "backend", "dure-claude-process-relay");
  fs.chmodSync(controlPlaneBin, 0o755);
  fs.chmodSync(claudeRelayBin, 0o755);

  const resources = path.join(root, "src-tauri", "resources");
  fs.mkdirSync(resources, { recursive: true });
  const temporary = fs.mkdtempSync(path.join(resources, ".dure-cli-stage-"));
  const destination = path.join(resources, "dure-cli");
  try {
    const cleanEnv = { ...environment };
    delete cleanEnv.CARGO_BUILD_TARGET;
    delete cleanEnv.GH_TOKEN;
    delete cleanEnv.GITHUB_TOKEN;
    for (const key of Object.keys(cleanEnv)) {
      if (
        /^(DURE_CLI_|HEBBIAN_IDE_CLI_|DURE_HMUX_|HMUX_BUILD_ID$|DURE_CONTROL_PLANE_BIN$|DURE_CLAUDE_PROCESS_RELAY_BIN$)/.test(
          key,
        )
      ) {
        delete cleanEnv[key];
      }
    }
    execute(
      process.execPath,
      [path.join(root, "scripts", "install-dure-cli.mjs"), "--bundle", path.join(temporary, "payload")],
      {
        cwd: root,
        env: {
          ...cleanEnv,
          DURE_APP_CHANNEL: "stable",
          DURE_CLI_SOURCE_REVISION: sourceCommit,
          DURE_HMUX_BIN: path.join(root, "src-tauri", "binaries", `hmux-${MACOS_TARGET}`),
          DURE_HMUX_RUNTIME_BIN: path.join(root, "src-tauri", "binaries", `hmux-runtime-${MACOS_TARGET}`),
          DURE_HMUX_BUILD_ID: `release-${sourceCommit}`,
          DURE_CONTROL_PLANE_BIN: controlPlaneBin,
          DURE_CLAUDE_PROCESS_RELAY_BIN: claudeRelayBin,
          APPLE_SIGNING_IDENTITY: identity,
        },
      },
    );
    if (fs.existsSync(destination)) fs.rmSync(destination, { recursive: true });
    fs.renameSync(path.join(temporary, "payload"), destination);
  } finally {
    fs.rmSync(temporary, { recursive: true, force: true });
  }
}

function stagePrebuiltDictationHelper({ root, binary, identity, execute }) {
  const source = path.join(root, "crates/dure-app/dictation/helper");
  const folder = path.join(root, "src-tauri/resources/dictation");
  fs.mkdirSync(folder, { recursive: true });
  const temporary = fs.mkdtempSync(path.join(folder, ".stage-"));
  try {
    const app = path.join(temporary, HELPER_NAME);
    const contents = path.join(app, "Contents");
    fs.mkdirSync(path.join(contents, "MacOS"), { recursive: true });
    fs.mkdirSync(path.join(contents, "Resources"));
    const program = path.join(contents, "MacOS", HELPER_PROGRAM);
    fs.copyFileSync(binary, program);
    fs.chmodSync(program, 0o755);
    fs.copyFileSync(path.join(root, "src-tauri/icons/icon.icns"), path.join(contents, "Resources/icon.icns"));
    const info = path.join(contents, "Info.plist");
    fs.copyFileSync(path.join(source, "Info.plist"), info);
    const { version } = JSON.parse(fs.readFileSync(path.join(root, "src-tauri/tauri.conf.json"), "utf8"));
    for (const [key, value] of [
      ["CFBundleIdentifier", HELPER_IDENTIFIER],
      ["CFBundleShortVersionString", version],
      ["CFBundleVersion", version],
    ]) {
      execute("plutil", ["-replace", key, "-string", value, info], { cwd: root });
    }
    execute(
      "codesign",
      [
        "--force",
        "--sign",
        identity,
        "--options",
        "runtime",
        "--timestamp",
        "--entitlements",
        path.join(source, "microphone.entitlements"),
        app,
      ],
      { cwd: root },
    );
    const destination = path.join(folder, HELPER_NAME);
    fs.rmSync(destination, { recursive: true, force: true });
    fs.renameSync(app, destination);
    console.log(`Staged ${path.relative(root, destination)} (${HELPER_IDENTIFIER})`);
  } finally {
    fs.rmSync(temporary, { recursive: true, force: true });
  }
}

function placeMacosHmuxSidecars({ root, hmuxDir, environment, execute, verifyRuntime }) {
  const guardScript = path.join(root, "scripts/guard-hmux-app-stage.mjs");
  if (fs.existsSync(guardScript)) {
    execute(process.execPath, [guardScript], { cwd: root, env: environment });
  }
  const binariesDir = path.join(root, "src-tauri/binaries");
  fs.mkdirSync(binariesDir, { recursive: true });
  for (const name of SIDECARS) {
    const source = path.join(hmuxDir, "sidecars", MACOS_TARGET, name);
    const destination = path.join(binariesDir, `${name}-${MACOS_TARGET}`);
    const temporary = path.join(binariesDir, `.${name}-${MACOS_TARGET}.${process.pid}`);
    fs.copyFileSync(source, temporary);
    fs.chmodSync(temporary, 0o755);
    fs.renameSync(temporary, destination);
  }
  verifyRuntime(root, path.join(binariesDir, `hmux-runtime-${MACOS_TARGET}`));
}

/**
 * Phase 1 inside `build` (before frontend/Rust compilation and before signing
 * credentials enter the job): fetches this run's `macos-hmux` artifact,
 * verifies its receipt and SHA-256 digests, stages `src-tauri/binaries/`,
 * verifies `hmux-runtime` execution, and records `sidecar-stage.json` so
 * `dist/` and `dure` compile once with the real backend runtime fingerprint.
 */
export async function stageMacosHmuxSidecars({
  root = process.cwd(),
  environment = process.env,
  platform = process.platform,
  arch = process.arch,
  execute = run,
  takeArtifact = takeMacosArtifact,
  verifyFingerprint = computeBackendRuntimeFingerprint,
  verifyRuntime = verifyProductRuntime,
} = {}) {
  requireAppleSiliconMac(platform, arch, "macOS Hmux sidecar staging");
  const hmuxArtifact = environment.DURE_MACOS_HMUX_ARTIFACT;
  const assemblyDir = environment.DURE_MACOS_ASSEMBLY_DIR;
  if (!hmuxArtifact || !assemblyDir || !path.isAbsolute(assemblyDir)) {
    throw new Error("DURE_MACOS_HMUX_ARTIFACT and an absolute DURE_MACOS_ASSEMBLY_DIR are required");
  }
  const sourceCommit = cleanCommit(root);
  fs.mkdirSync(assemblyDir, { recursive: true });
  const hmuxDir = path.join(assemblyDir, "macos-hmux");

  await takeArtifact({
    name: hmuxArtifact,
    archiveFile: "macos-hmux.tar.gz",
    jobName: MACOS_HMUX_JOB,
    directory: hmuxDir,
    environment,
  });

  readMacosArtifactReceipt(root, hmuxDir, "macos-hmux");
  placeMacosHmuxSidecars({ root, hmuxDir, environment, execute, verifyRuntime });
  const fingerprint = verifyFingerprint(root);
  fs.writeFileSync(
    path.join(assemblyDir, SIDECAR_STAGE_RECORD),
    `${JSON.stringify({ schemaVersion: 1, sourceCommit, fingerprint }, null, 2)}\n`,
  );
  return { sourceCommit, fingerprint };
}

function readSidecarStageRecord(assemblyDir, sourceCommit) {
  const recordPath = path.join(assemblyDir, SIDECAR_STAGE_RECORD);
  if (!fs.existsSync(recordPath)) return null;
  const record = JSON.parse(fs.readFileSync(recordPath, "utf8"));
  if (
    record?.schemaVersion !== 1 ||
    !/^[0-9a-f]{40}$/.test(record.sourceCommit ?? "") ||
    typeof record.fingerprint !== "string" ||
    !record.fingerprint.startsWith("git-object-v1:")
  ) {
    throw new Error(`${SIDECAR_STAGE_RECORD} is invalid`);
  }
  if (record.sourceCommit !== sourceCommit) {
    throw new Error(
      `${SIDECAR_STAGE_RECORD} was staged for ${record.sourceCommit}, not ${sourceCommit}`,
    );
  }
  return record;
}

/**
 * Fetches this run's prebuilt `macos-hmux` (reusing the unpacked directory
 * from `stage-hmux-sidecars` when present), `macos-backend` (and optional
 * `linux-supply`) artifacts concurrently, checks every receipt and SHA-256
 * digest, stages and signs all macOS executables inside the protected `build`
 * job, packs published host tools when `src-tauri/tauri.host-tools.conf.json`
 * is present, and verifies the backend runtime fingerprint did not drift.
 */
export async function stageMacosRelease({
  root = process.cwd(),
  environment = process.env,
  platform = process.platform,
  arch = process.arch,
  execute = run,
  sign = signMacosExecutables,
  takeArtifact = takeMacosArtifact,
  takeLinuxSupply = takeRunSupply,
  stageLinuxSupply = stageLinuxSshPrograms,
  stageCheckoutHelper = stageCheckoutHelperArtifact,
  packTools = packHostTools,
  nodeProblem = packagedNodeProblem,
  hasDictationHelper = buildsDictationHelper,
  verifyFingerprint = computeBackendRuntimeFingerprint,
  verifyStatic = verifyStaticBinary,
  verifyRuntime = verifyProductRuntime,
} = {}) {
  requireAppleSiliconMac(platform, arch, "macOS release staging");
  const identity = environment.APPLE_SIGNING_IDENTITY?.trim() || "";
  if (!developerIdTeam(identity)) {
    throw new Error("macos_distribution_developer_id_required");
  }
  const hmuxArtifact = environment.DURE_MACOS_HMUX_ARTIFACT;
  const backendArtifact = environment.DURE_MACOS_BACKEND_ARTIFACT;
  const assemblyDir = environment.DURE_MACOS_ASSEMBLY_DIR;
  if (!hmuxArtifact || !backendArtifact || !assemblyDir || !path.isAbsolute(assemblyDir)) {
    throw new Error(
      "DURE_MACOS_HMUX_ARTIFACT, DURE_MACOS_BACKEND_ARTIFACT, and an absolute DURE_MACOS_ASSEMBLY_DIR are required",
    );
  }
  const linuxSupplyArtifact = environment.DURE_LINUX_SUPPLY_ARTIFACT || "";
  const linuxSupplyDir = environment.DURE_LINUX_SUPPLY_DIR || "";
  if (linuxSupplyArtifact && (!linuxSupplyDir || !path.isAbsolute(linuxSupplyDir))) {
    throw new Error("DURE_LINUX_SUPPLY_DIR must name the absolute directory the Linux supply goes to");
  }

  const sourceCommit = cleanCommit(root);
  requireCleanCliPayloadSources(root);
  const problem = nodeProblem(root);
  if (problem) throw new Error(problem);

  fs.mkdirSync(assemblyDir, { recursive: true });
  const hmuxDir = path.join(assemblyDir, "macos-hmux");
  const backendDir = path.join(assemblyDir, "macos-backend");
  const sidecarStage = readSidecarStageRecord(assemblyDir, sourceCommit);
  const reuseHmux = fs.existsSync(path.join(hmuxDir, RECEIPT));
  if (sidecarStage && !reuseHmux) {
    throw new Error(`${SIDECAR_STAGE_RECORD} exists without unpacked macos-hmux`);
  }

  // Fetch every remaining upstream build artifact concurrently so a failure in
  // any upstream job surfaces immediately rather than waiting behind another.
  const fetches = [
    takeArtifact({
      name: backendArtifact,
      archiveFile: "macos-backend.tar.gz",
      jobName: MACOS_BACKEND_JOB,
      directory: backendDir,
      environment,
    }),
  ];
  if (!reuseHmux) {
    fetches.push(
      takeArtifact({
        name: hmuxArtifact,
        archiveFile: "macos-hmux.tar.gz",
        jobName: MACOS_HMUX_JOB,
        directory: hmuxDir,
        environment,
      }),
    );
  }
  if (linuxSupplyArtifact) {
    fetches.push(
      takeLinuxSupply({
        name: linuxSupplyArtifact,
        directory: linuxSupplyDir,
        pollMs: 15_000,
        environment,
      }),
    );
  }
  await Promise.all(fetches);

  // Verify both receipts completely before placing anything into the checkout.
  const hmuxReceipt = readMacosArtifactReceipt(root, hmuxDir, "macos-hmux");
  const backendReceipt = readMacosArtifactReceipt(root, backendDir, "macos-backend");
  const expectLinuxInMacosArtifacts = !linuxSupplyArtifact;
  if (hmuxReceipt.includeLinuxSshPrograms !== expectLinuxInMacosArtifacts) {
    throw new Error(
      `macos-hmux includeLinuxSshPrograms=${hmuxReceipt.includeLinuxSshPrograms}, expected ${expectLinuxInMacosArtifacts}`,
    );
  }
  if (backendReceipt.includeLinuxSshPrograms !== expectLinuxInMacosArtifacts) {
    throw new Error(
      `macos-backend includeLinuxSshPrograms=${backendReceipt.includeLinuxSshPrograms}, expected ${expectLinuxInMacosArtifacts}`,
    );
  }
  const expectDictation = Boolean(hasDictationHelper(root));
  if (backendReceipt.dictationHelper !== expectDictation) {
    throw new Error(
      `macos-backend dictationHelper=${backendReceipt.dictationHelper}, expected ${expectDictation}`,
    );
  }

  // 1. Verify or stage macOS Hmux sidecars (unsigned here; install-dure-cli
  //    signs its owned copy inside dure-cli and tauri.macos-package.conf.json
  //    links to it). When phase 1 already staged them before `dure` compiled,
  //    confirm the exact staged bytes still match the verified receipt.
  if (sidecarStage) {
    const binariesDir = path.join(root, "src-tauri/binaries");
    for (const name of SIDECARS) {
      const staged = path.join(binariesDir, `${name}-${MACOS_TARGET}`);
      const expectedDigest = hmuxReceipt.files[`sidecars/${MACOS_TARGET}/${name}`];
      if (!fs.existsSync(staged) || digest(staged) !== expectedDigest) {
        throw new Error(`staged sidecar ${name}-${MACOS_TARGET} differs from verified macos-hmux receipt`);
      }
    }
  } else {
    placeMacosHmuxSidecars({ root, hmuxDir, environment, execute, verifyRuntime });
  }

  // 2. Stage and sign macOS SSH host Hmux runtime tree.
  const macosRemoteTree = path.join(root, "src-tauri/resources/hmux-remote", MACOS_TARGET);
  replaceHmuxRemoteTree(path.join(hmuxDir, "hmux-remote", MACOS_TARGET), macosRemoteTree);
  requireOwnBuildId(macosRemoteTree);
  sign(
    SIDECARS.map((name) => path.join(macosRemoteTree, "bin", name)),
    identity,
  );

  // 3. Stage Dure CLI bundle from prebuilt control plane, relay, and sidecars.
  stagePrebuiltDureCli({ root, sourceCommit, backendDir, identity, environment, execute });

  // 4. Stage and sign macOS remote Git checkout helper.
  const helperOutputRoot = path.join(root, "src-tauri/resources", CHECKOUT_HELPER_DIR);
  const helperOutput = path.join(helperOutputRoot, MACOS_TARGET);
  fs.mkdirSync(helperOutputRoot, { recursive: true });
  const helperStage = fs.mkdtempSync(path.join(helperOutputRoot, `.stage-${MACOS_TARGET}.`));
  try {
    const helper = path.join(helperStage, "dure-git-checkout-helper");
    fs.copyFileSync(path.join(backendDir, "backend", "dure-git-checkout-helper"), helper);
    fs.chmodSync(helper, 0o755);
    sign([helper], identity);
    if (fs.existsSync(helperOutput)) {
      if (!fs.lstatSync(helperOutput).isDirectory()) {
        throw new Error(`checkout helper output is not a directory: ${helperOutput}`);
      }
      fs.rmSync(helperOutput, { recursive: true });
    }
    fs.renameSync(helperStage, helperOutput);
  } finally {
    fs.rmSync(helperStage, { recursive: true, force: true });
  }

  // 5. Package and sign Dure Dictation.app from prebuilt microphone helper binary.
  if (backendReceipt.dictationHelper) {
    stagePrebuiltDictationHelper({
      root,
      binary: path.join(backendDir, "dictation", HELPER_PROGRAM),
      identity,
      execute,
    });
  }

  // 6. Stage Linux SSH host programs from the Linux supply or macOS job artifacts.
  if (linuxSupplyArtifact) {
    stageLinuxSupply({ root, supply: linuxSupplyDir });
  } else {
    for (const triple of LINUX_TARGETS) {
      const tree = path.join(root, "src-tauri/resources/hmux-remote", triple);
      replaceHmuxRemoteTree(path.join(hmuxDir, "hmux-remote", triple), tree);
      requireOwnBuildId(tree);
      for (const name of SIDECARS) verifyStatic(root, triple, path.join(tree, "bin", name));
    }
    stageCheckoutHelper(root, path.join(backendDir, CHECKOUT_HELPER_DIR));
  }

  // 7. Pack published SSH host tool archives when the source uses them (#4117).
  const hostToolsConfig = path.join(root, "src-tauri/tauri.host-tools.conf.json");
  if (fs.existsSync(hostToolsConfig) && environment.DURE_HOST_TOOLS_ARCHIVES) {
    await packTools({ root, archives: environment.DURE_HOST_TOOLS_ARCHIVES });
  }

  // 8. Prove the staged hmux-runtime produces a valid backend runtime
  //    fingerprint, and confirm it still matches what `dist/` and `dure`
  //    compiled against when phase 1 staged the sidecars earlier.
  const fingerprint = verifyFingerprint(root);
  if (sidecarStage && fingerprint !== sidecarStage.fingerprint) {
    throw new Error(
      `backend runtime fingerprint drifted after sidecar staging: compiled with ${sidecarStage.fingerprint}, now ${fingerprint}`,
    );
  }
  return {
    sourceCommit,
    fingerprint,
    dictationHelper: backendReceipt.dictationHelper,
    linuxSource: linuxSupplyArtifact ? "supply" : "macos-jobs",
  };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    const [command, directory, ...extra] = process.argv.slice(2);
    if (command === "supply-hmux" && directory && extra.length === 0) {
      console.log(supplyMacosHmux({ output: path.resolve(directory) }));
    } else if (command === "supply-backend" && directory && extra.length === 0) {
      console.log(supplyMacosBackend({ output: path.resolve(directory) }));
    } else if (command === "stage-hmux-sidecars" && !directory && extra.length === 0) {
      const result = await stageMacosHmuxSidecars();
      console.log(
        `Staged macOS Hmux sidecars for ${result.sourceCommit} (fingerprint=${result.fingerprint})`,
      );
    } else if (command === "stage" && !directory && extra.length === 0) {
      const result = await stageMacosRelease();
      console.log(
        `Staged macOS release for ${result.sourceCommit} (linux=${result.linuxSource}, fingerprint=${result.fingerprint})`,
      );
    } else {
      throw new Error(
        "usage: macos-release-assembly.mjs supply-hmux <new-output-directory> | supply-backend <new-output-directory> | stage-hmux-sidecars | stage",
      );
    }
  } catch (error) {
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  }
}
