import { createHash } from "node:crypto";
import {
  lstatSync,
  mkdirSync,
  readFileSync,
  readdirSync,
} from "node:fs";
import { ownerDirectory as isOwnerDirectory, ownerOnly, realPath, regularProgram, writableByOthers } from "./owner-file.mjs";
import { dirname, isAbsolute, join, resolve } from "node:path";

const DRIVER_DIRECTORY = join("provider-drivers", "claude");
const RELAY_COMMAND =
  process.platform === "win32"
    ? "dure-claude-process-relay.exe"
    : "dure-claude-process-relay";
const NODE_COMMAND = process.platform === "win32" ? "node.exe" : "node";
const VERSION = /^\d+\.\d+\.\d+$/u;

/** What a bundle with each fault has wrong, as a person reads it, and what
 * repairs it in place of an update: run `command` to `remedy`. */
export const BUNDLE_FAULT_REPAIRS = Object.freeze({
  writable_by_others: Object.freeze({
    problem: "a file of this Dure CLI bundle can be changed by its group or by other users",
    command: "dure install --global",
    remedy: "remove that write access",
  }),
});

/** A bundled runtime this CLI refuses. `reason` names the part refused;
 * `fault`, when there is one, what is wrong with it that a repair other than
 * an update fixes: "writable_by_others" for a file its group or other users
 * can change. */
export class ClaudeStructuredRuntimeBundleError extends Error {
  constructor(reason, { fault, ...options } = {}) {
    super(
      `the bundled Claude structured runtime is invalid: ${reason}${fault ? ` (${fault})` : ""}`,
      options,
    );
    this.code = "claude_structured_runtime_bundle_invalid";
    this.reason = reason;
    if (fault) this.fault = fault;
    this.name = "ClaudeStructuredRuntimeBundleError";
  }
}

function invalid(reason, options) {
  throw new ClaudeStructuredRuntimeBundleError(reason, options);
}

function readJson(pathname, reason) {
  let value;
  try {
    value = JSON.parse(readFileSync(pathname, "utf8"));
  } catch (error) {
    invalid(reason, { cause: error });
  }
  if (!value || typeof value !== "object" || Array.isArray(value)) {
    invalid(reason);
  }
  return value;
}

// `bundled`: the file is this CLI bundle's own, which a reinstall repairs, so
// write access for other users is named as its fault.
function regularFile(pathname, { executable = false, reason, bundled = true }) {
  let path;
  let stat;
  try {
    stat = lstatSync(pathname, { bigint: true });
    if (stat.isSymbolicLink()) invalid(reason);
    path = realPath(pathname);
  } catch (error) {
    if (error instanceof ClaudeStructuredRuntimeBundleError) throw error;
    invalid(reason, { cause: error });
  }
  if (
    !stat.isFile() ||
    stat.size < 1n ||
    stat.size > 512n * 1024n * 1024n ||
    (executable && !regularProgram(stat)) ||
    (process.platform === "win32" && !ownerOnly(stat))
  ) {
    invalid(reason);
  }
  // Last, so that the fault names a file whose write access is all that is wrong.
  if (writableByOthers(stat)) {
    invalid(reason, bundled ? { fault: "writable_by_others" } : {});
  }
  return path;
}

function ownerDirectory(pathname, reason) {
  let stat;
  try {
    stat = lstatSync(pathname, { bigint: true });
  } catch (error) {
    invalid(reason, { cause: error });
  }
  if (!isOwnerDirectory(stat)) {
    invalid(reason);
  }
  return realPath(pathname);
}

function ensureRuntimeRoot(appRoot) {
  if (!isAbsolute(appRoot)) invalid("app_root_invalid");
  const runtimesRoot = join(resolve(appRoot), "runtimes");
  const runtimeRoot = join(runtimesRoot, "claude-code");
  for (const directory of [runtimesRoot, runtimeRoot]) {
    try {
      mkdirSync(directory, { mode: 0o700 });
    } catch (error) {
      if (error?.code !== "EEXIST") {
        invalid("runtime_root_unsafe", { cause: error });
      }
    }
    ownerDirectory(directory, "runtime_root_unsafe");
  }
  return realPath(runtimeRoot);
}

function pathExists(pathname) {
  try {
    lstatSync(pathname);
    return true;
  } catch (error) {
    if (error?.code === "ENOENT") return false;
    throw error;
  }
}

function runtimePayloadDigest({
  claudeCodeVersion,
  driverRoot,
  nodeVersion,
  relayBin,
  sdkVersion,
}) {
  const runtimeFiles = readdirSync(driverRoot)
    .filter(
      (name) =>
        name === "package.json" ||
        name === "pnpm-lock.yaml" ||
        name === "pnpm-workspace.yaml" ||
        (name.endsWith(".mjs") && !name.endsWith(".test.mjs")),
    )
    .sort();
  const digest = createHash("sha256");
  for (const name of runtimeFiles) {
    digest.update(name).update("\0");
    digest.update(readFileSync(join(driverRoot, name))).update("\0");
  }
  digest
    .update(readFileSync(relayBin))
    .update("\0")
    .update(String(lstatSync(relayBin).mode & 0o111))
    .update("\0");
  digest
    .update(nodeVersion)
    .update("\0")
    .update(sdkVersion)
    .update("\0")
    .update(claudeCodeVersion);
  return digest.digest("hex");
}

export function resolveBundledClaudeStructuredRuntimePayload({
  cliScriptPath,
  nodeVersion = process.versions.node,
}) {
  const cliRoot = dirname(resolve(cliScriptPath));
  const driverRoot = join(cliRoot, DRIVER_DIRECTORY);
  const relayCandidate = join(cliRoot, RELAY_COMMAND);
  const entrypointCandidate = join(driverRoot, "shared-sdk-host-entrypoint.mjs");
  const driverManifestCandidate = join(driverRoot, "package.json");
  const sdkManifestCandidate = join(
    driverRoot,
    "node_modules",
    "@anthropic-ai",
    "claude-agent-sdk",
    "package.json",
  );
  const candidates = [
    relayCandidate,
    entrypointCandidate,
    driverManifestCandidate,
    sdkManifestCandidate,
  ];
  const present = candidates.map(pathExists);
  if (present.every((value) => !value)) return null;
  if (present.some((value) => !value)) invalid("payload_incomplete");

  const driverManifest = readJson(driverManifestCandidate, "driver_manifest_invalid");
  const sdkVersion = driverManifest.dependencies?.["@anthropic-ai/claude-agent-sdk"];
  if (!VERSION.test(sdkVersion ?? "")) invalid("sdk_version_invalid");
  if (driverManifest.engines?.node !== nodeVersion) {
    invalid("node_version_mismatch");
  }
  const sdkManifest = readJson(sdkManifestCandidate, "sdk_manifest_invalid");
  if (
    sdkManifest.version !== sdkVersion ||
    !VERSION.test(sdkManifest.claudeCodeVersion ?? "")
  ) {
    invalid("sdk_manifest_mismatch");
  }

  const hostEntrypoint = regularFile(entrypointCandidate, {
    reason: "entrypoint_invalid",
  });
  const relayBin = regularFile(relayCandidate, {
    executable: true,
    reason: "relay_invalid",
  });
  return Object.freeze({
    claudeCodeVersion: sdkManifest.claudeCodeVersion,
    payloadDigest: runtimePayloadDigest({
      claudeCodeVersion: sdkManifest.claudeCodeVersion,
      driverRoot,
      nodeVersion,
      relayBin,
      sdkVersion,
    }),
    hostEntrypoint,
    relayBin,
    sdkVersion,
  });
}

/** The Node that starts a bundle's runtime: the one that runs this CLI, or, for
 * another release's bundle made for another version, the one that bundle carries.
 * The CLI starts an older backend again where that is installed, and a release may
 * bring a new Node. The driver itself checks its version once more as it starts. */
function nodeOf(cliScriptPath) {
  const running = { bundled: false, executable: process.execPath, version: process.versions.node };
  const cliRoot = dirname(resolve(cliScriptPath));
  const executable = join(cliRoot, NODE_COMMAND);
  const manifest = join(cliRoot, DRIVER_DIRECTORY, "package.json");
  if (!pathExists(executable) || !pathExists(manifest)) return running;
  const version = readJson(manifest, "driver_manifest_invalid").engines?.node;
  const same = version === running.version || realPath(executable) === realPath(process.execPath);
  if (same || !VERSION.test(version ?? "")) return running;
  return { bundled: true, executable, version };
}

export function resolveBundledClaudeStructuredRuntime({
  appRoot,
  cliScriptPath,
  nodeExecutable,
  nodeVersion,
  platform = process.platform,
}) {
  if (platform !== "darwin" && platform !== "linux") return null;
  const node = nodeOf(cliScriptPath);
  const payload = resolveBundledClaudeStructuredRuntimePayload({
    cliScriptPath,
    nodeVersion: nodeVersion ?? node.version,
  });
  if (!payload) return null;
  return Object.freeze({
    ...payload,
    // The Node that runs this CLI may be the person's own, not the bundle's.
    nodeBin: regularFile(nodeExecutable ?? node.executable, {
      bundled: node.bundled && !nodeExecutable,
      executable: true,
      reason: "node_invalid",
    }),
    runtimeRoot: ensureRuntimeRoot(appRoot),
  });
}

export function claudeStructuredRuntimeArguments(runtime) {
  if (!runtime) return [];
  return [
    "--claude-node-bin",
    runtime.nodeBin,
    "--claude-host-entrypoint",
    runtime.hostEntrypoint,
    "--claude-relay-bin",
    runtime.relayBin,
    "--claude-runtime-root",
    runtime.runtimeRoot,
  ];
}
