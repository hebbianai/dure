import { createHash, randomUUID } from "node:crypto";
import {
  closeSync,
  fsyncSync,
  linkSync,
  lstatSync,
  mkdirSync,
  openSync,
  renameSync,
  unlinkSync,
  writeSync,
} from "node:fs";
import { join } from "node:path";
import { isDeepStrictEqual } from "node:util";
import { boundedText, exactKeys, record } from "./contracts/wire-validation.mjs";
import { readOwnerFile } from "./owner-file-read.mjs";
import { retryWhileHeld, syncDirectory, ownerDirectory as isOwnerDirectory } from "./owner-file.mjs";
import { LocalBackendError } from "./local-backend-error.mjs";
import {
  identityPath,
  LOCAL_EXECUTABLE_IDENTITY_KEYS,
  parseLocalExecutableIdentity,
  sameInstallation,
  withoutMountDevices,
} from "./local-backend-executable-identity.mjs";
import { GENERATION_RUNNING_STATUS, serviceStartLimitMs } from "./local-backend-service-wait.mjs";
import { runBoundedCommand } from "./bounded-command.mjs";
import { comparePackageVersions } from "./package-version.mjs";
import { spawnSync } from "./program-launch.mjs";
import { installedRelease } from "./runtime-diagnostics.mjs";

const INTENT_DIRECTORY = "replacement-intents";
const INTENT_KIND = "dure.local_backend_replacement_intent";
const MAX_INTENT_BYTES = 16 * 1024;
const GENERATION = /^local-v1-[a-f0-9]{32}$/;
const HMUX_IDENTITY_KEYS = [
  ...LOCAL_EXECUTABLE_IDENTITY_KEYS,
  "runtimeExecutablePath",
  "runtimeExecutableDevice",
  "runtimeExecutableInode",
  "runtimeExecutableSize",
  "runtimeExecutableModified",
  "runtimeExecutableSha256",
  "discoveryRoot",
  "discoveryDevice",
  "discoveryInode",
];
const DECIMAL_IDENTITY = /^[0-9]{1,64}$/;

function fail(code, options) {
  throw new LocalBackendError(code, options);
}

// Build IDs and paths here are bounded in UTF-16 code units.
const UTF16 = Object.freeze({ unit: "utf16" });

export function controlPlaneBuildSequence(buildId) {
  if (!boundedText(buildId, 160, UTF16)) return null;
  const match =
    /^dure-control-plane\/v([1-9][0-9]*)-[a-zA-Z0-9._:/-]+$/.exec(buildId);
  if (!match) return null;
  const sequence = Number(match[1]);
  return Number.isSafeInteger(sequence) ? sequence : null;
}

function assertBuildDirection(sourceBuildId, targetBuildId) {
  const sourceSequence = controlPlaneBuildSequence(sourceBuildId);
  if (sourceSequence === null) return;
  const targetSequence = controlPlaneBuildSequence(targetBuildId);
  if (
    targetSequence === null ||
    targetSequence < sourceSequence ||
    (targetSequence === sourceSequence && targetBuildId !== sourceBuildId)
  ) {
    fail("local_backend_replacement_downgrade");
  }
}

// Several releases share one control-plane build, so within one build only the
// release tells an older one from a newer; across builds the build order above
// decides. An older release goes in only when the caller allows a downgrade. A
// side that is no release (a source or development build) can't be ordered,
// and is not refused.
function assertReleaseDirection(sourceDescriptor, targetBuildId, targetControlPlaneIdentity) {
  if (sourceDescriptor.buildId !== targetBuildId) return;
  const releases = {
    running: installedRelease(sourceDescriptor.controlPlaneIdentity?.executablePath),
    target: installedRelease(targetControlPlaneIdentity.executablePath),
  };
  if (comparePackageVersions(releases.target, releases.running) < 0) {
    fail("local_backend_release_downgrade", { releases });
  }
}

function ownerDirectory(path) {
  const stat = lstatSync(path, { bigint: true });
  if (!isOwnerDirectory(stat)) {
    fail("local_backend_replacement_intent_unsafe");
  }
}

function intentDirectory(root, { create = true } = {}) {
  const backendRoot = join(root, "backend");
  try {
    ownerDirectory(backendRoot);
    const directory = join(backendRoot, INTENT_DIRECTORY);
    if (create) {
      mkdirSync(directory, { mode: 0o700 });
      syncDirectory(backendRoot);
    }
    ownerDirectory(directory);
    return directory;
  } catch (error) {
    if (error instanceof LocalBackendError) throw error;
    if (error?.code === "ENOENT" && !create) return null;
    if (error?.code === "EEXIST") {
      const directory = join(backendRoot, INTENT_DIRECTORY);
      ownerDirectory(directory);
      return directory;
    }
    fail("local_backend_replacement_intent_unavailable", { cause: error });
  }
}

function intentPath(root, sourceGeneration, options) {
  if (!GENERATION.test(sourceGeneration)) {
    fail("local_backend_replacement_intent_invalid");
  }
  const directory = intentDirectory(root, options);
  return directory === null ? null : join(directory, `${sourceGeneration}.json`);
}

function readOwnerSource(path) {
  return readOwnerFile(path, MAX_INTENT_BYTES, { intent: true });
}

function parseExecutableIdentity(value) {
  const identity = parseLocalExecutableIdentity(value);
  if (identity === null) {
    fail("local_backend_replacement_intent_invalid");
  }
  return identity;
}

function parseHmuxIdentity(value) {
  if (
    !exactKeys(value, HMUX_IDENTITY_KEYS) ||
    !boundedText(value.discoveryRoot, 4_096, UTF16) ||
    !identityPath(value.discoveryRoot) ||
    !DECIMAL_IDENTITY.test(value.discoveryDevice) ||
    !DECIMAL_IDENTITY.test(value.discoveryInode)
  ) {
    fail("local_backend_replacement_intent_invalid");
  }
  const runtime = parseExecutableIdentity({
    executablePath: value.runtimeExecutablePath,
    executableDevice: value.runtimeExecutableDevice,
    executableInode: value.runtimeExecutableInode,
    executableSize: value.runtimeExecutableSize,
    executableModified: value.runtimeExecutableModified,
    executableSha256: value.runtimeExecutableSha256,
  });
  return {
    ...parseExecutableIdentity(
      Object.fromEntries(
        LOCAL_EXECUTABLE_IDENTITY_KEYS.map((key) => [key, value[key]]),
      ),
    ),
    runtimeExecutablePath: runtime.executablePath,
    runtimeExecutableDevice: runtime.executableDevice,
    runtimeExecutableInode: runtime.executableInode,
    runtimeExecutableSize: runtime.executableSize,
    runtimeExecutableModified: runtime.executableModified,
    runtimeExecutableSha256: runtime.executableSha256,
    discoveryRoot: value.discoveryRoot,
    discoveryDevice: value.discoveryDevice,
    discoveryInode: value.discoveryInode,
  };
}

function parseSourceEndpoint(value) {
  if (
    !exactKeys(value, ["generation", "buildId", "hmuxIdentity"]) ||
    !GENERATION.test(value.generation) ||
    !(boundedText(value.buildId, 256, UTF16) || value.buildId === null)
  ) {
    fail("local_backend_replacement_intent_invalid");
  }
  return {
    generation: value.generation,
    buildId: value.buildId,
    hmuxIdentity:
      value.hmuxIdentity === null ? null : parseHmuxIdentity(value.hmuxIdentity),
  };
}

function parseTargetEndpoint(value) {
  if (
    !exactKeys(value, [
      "generation",
      "buildId",
      "controlPlaneIdentity",
      "hmuxIdentity",
    ]) ||
    !GENERATION.test(value.generation) ||
    !boundedText(value.buildId, 256, UTF16)
  ) {
    fail("local_backend_replacement_intent_invalid");
  }
  return {
    generation: value.generation,
    buildId: value.buildId,
    controlPlaneIdentity: parseExecutableIdentity(value.controlPlaneIdentity),
    hmuxIdentity: parseHmuxIdentity(value.hmuxIdentity),
  };
}

function parseIntent(source) {
  let value;
  try {
    value = JSON.parse(source);
  } catch {
    fail("local_backend_replacement_intent_invalid");
  }
  if (
    !exactKeys(value, [
      "schemaVersion",
      "kind",
      "source",
      "target",
      "createdAtMs",
    ]) ||
    value.schemaVersion !== 1 ||
    value.kind !== INTENT_KIND ||
    !Number.isSafeInteger(value.createdAtMs) ||
    value.createdAtMs < 0
  ) {
    fail("local_backend_replacement_intent_invalid");
  }
  const intent = {
    schemaVersion: 1,
    kind: INTENT_KIND,
    source: parseSourceEndpoint(value.source),
    target: parseTargetEndpoint(value.target),
    createdAtMs: value.createdAtMs,
  };
  if (intent.source.generation === intent.target.generation) {
    fail("local_backend_replacement_intent_invalid");
  }
  return intent;
}

function descriptorHmuxIdentity(descriptor) {
  if (
    descriptor.hmuxExecutablePath === undefined ||
    descriptor.hmuxRuntimeExecutablePath === undefined
  ) {
    return null;
  }
  return {
    executablePath: descriptor.hmuxExecutablePath,
    executableDevice: descriptor.hmuxExecutableDevice,
    executableInode: descriptor.hmuxExecutableInode,
    executableSize: descriptor.hmuxExecutableSize,
    executableModified: descriptor.hmuxExecutableModified,
    executableSha256: descriptor.hmuxExecutableSha256,
    runtimeExecutablePath: descriptor.hmuxRuntimeExecutablePath,
    runtimeExecutableDevice: descriptor.hmuxRuntimeExecutableDevice,
    runtimeExecutableInode: descriptor.hmuxRuntimeExecutableInode,
    runtimeExecutableSize: descriptor.hmuxRuntimeExecutableSize,
    runtimeExecutableModified: descriptor.hmuxRuntimeExecutableModified,
    runtimeExecutableSha256: descriptor.hmuxRuntimeExecutableSha256,
    discoveryRoot: descriptor.hmuxDiscoveryRoot,
    discoveryDevice: descriptor.hmuxDiscoveryDevice,
    discoveryInode: descriptor.hmuxDiscoveryInode,
  };
}

// Whether a descriptor records the same payload as the observed control plane
// and Hmux toolchain: the same bytes, wherever they are installed.
export function descriptorRecordsPayload(
  descriptor,
  controlPlaneIdentity,
  hmuxIdentity,
) {
  const recorded = parseLocalExecutableIdentity(descriptor.controlPlaneIdentity);
  const observed = parseLocalExecutableIdentity(controlPlaneIdentity);
  return (
    recorded !== null &&
    observed !== null &&
    recorded.executableSize === observed.executableSize &&
    recorded.executableSha256 === observed.executableSha256 &&
    descriptor.hmuxExecutableSize === hmuxIdentity.executableSize &&
    descriptor.hmuxExecutableSha256 === hmuxIdentity.executableSha256 &&
    descriptor.hmuxRuntimeExecutableSize === hmuxIdentity.runtimeExecutableSize &&
    descriptor.hmuxRuntimeExecutableSha256 === hmuxIdentity.runtimeExecutableSha256 &&
    descriptor.hmuxDiscoveryRoot === hmuxIdentity.discoveryRoot
  );
}

// Whether a descriptor records the observed control plane and Hmux toolchain
// as installed files. A running service runs exactly the recorded files. One
// that is not running may be one a reboot stopped, whose filesystems a remount
// gave other device numbers, so it restarts from the same installation.
export function descriptorRecordsInstallation(
  descriptor,
  controlPlaneIdentity,
  hmuxIdentity,
  { running },
) {
  const matches = running ? isDeepStrictEqual : sameInstallation;
  return (
    matches(descriptor.controlPlaneIdentity, controlPlaneIdentity) &&
    matches(descriptorHmuxIdentity(descriptor), hmuxIdentity)
  );
}

function descriptorControlPlaneIdentityMatches(descriptor, identity, { running = true } = {}) {
  const matches = running ? same : sameInstallation;
  return (
    descriptor.controlPlaneIdentity === undefined ||
    matches(descriptor.controlPlaneIdentity, identity)
  );
}

function sameSourceInstallation(left, right) {
  return (
    left.generation === right.generation &&
    left.buildId === right.buildId &&
    sameInstallation(left.hmuxIdentity, right.hmuxIdentity)
  );
}

function sameTargetInstallation(left, right) {
  return (
    left.generation === right.generation &&
    left.buildId === right.buildId &&
    sameInstallation(left.controlPlaneIdentity, right.controlPlaneIdentity) &&
    sameInstallation(left.hmuxIdentity, right.hmuxIdentity)
  );
}

function sourceEndpoint(descriptor) {
  return {
    generation: descriptor.generation,
    buildId: descriptor.buildId ?? null,
    hmuxIdentity: descriptorHmuxIdentity(descriptor),
  };
}

function targetEndpoint(
  sourceGeneration,
  buildId,
  controlPlaneIdentity,
  hmuxIdentity,
) {
  const targetIdentity = {
    buildId,
    controlPlaneIdentity: parseExecutableIdentity(controlPlaneIdentity),
    hmuxIdentity: parseHmuxIdentity(hmuxIdentity),
  };
  // Omit mount-assigned device numbers from the generation digest so an
  // interrupted staged replacement followed by a remount converges on the
  // same target generation (#1999).
  const digest = createHash("sha256")
    .update(
      JSON.stringify({
        schemaVersion: 1,
        sourceGeneration,
        target: {
          buildId: targetIdentity.buildId,
          controlPlaneIdentity: withoutMountDevices(targetIdentity.controlPlaneIdentity),
          hmuxIdentity: withoutMountDevices(targetIdentity.hmuxIdentity),
        },
      }),
    )
    .digest("hex");
  return {
    generation: `local-v1-${digest.slice(0, 32)}`,
    ...targetIdentity,
  };
}

/** The intent at `path`, or null when there is none that can be read. */
function readIntent(path) {
  try {
    const source = readOwnerSource(path);
    return source === null ? null : parseIntent(source);
  } catch (error) {
    if (error instanceof LocalBackendError) return null;
    throw error;
  }
}

function same(left, right) {
  return isDeepStrictEqual(left, right);
}

/** Records `intent`, of which a source has one. Another that is there already
 * belongs to an update that runs now, or is left from one that ended before it
 * switched. One that runs goes on, unless `intent` is for a newer Dure: then
 * its staged backend finds this intent and ends itself. */
function writeIntent(root, intent, { executable, environment }) {
  const directory = intentDirectory(root);
  const path = join(directory, `${intent.source.generation}.json`);
  const source = `${JSON.stringify(intent, null, 2)}\n`;
  const temporary = join(directory, `.replacement-${randomUUID()}.tmp`);
  let descriptor;
  let persisted;
  try {
    descriptor = openSync(temporary, "wx", 0o600);
    writeSync(descriptor, source);
    fsyncSync(descriptor);
    closeSync(descriptor);
    descriptor = undefined;
    try {
      linkSync(temporary, path);
    } catch (error) {
      if (error?.code !== "EEXIST") throw error;
      persisted = readIntent(path);
      if (persisted !== null) {
        if (same(persisted.source, intent.source) && same(persisted.target, intent.target)) return persisted;
        const stopped =
          generationState({ executable, root, generation: persisted.target.generation, environment }) === "stopped";
        // Same installation after a remount with a stopped target: refresh the
        // journaled device numbers in place instead of refusing as recovering.
        const remountedSame = stopped &&
          sameSourceInstallation(persisted.source, intent.source) &&
          sameTargetInstallation(persisted.target, intent.target);
        if (!remountedSame) {
          // Its backend holds no lock yet in the first moments of an update.
          const age = intent.createdAtMs - persisted.createdAtMs;
          const runs = (age >= 0 && age < serviceStartLimitMs()) || !stopped;
          if (runs && !newerTarget(intent.target, persisted.target)) fail("recovering");
        }
      }
      retryWhileHeld(() => {
        if (process.platform === "win32" && !same(persisted, readIntent(path))) fail("recovering");
        renameSync(temporary, path);
      });
    }
    syncDirectory(directory);
  } catch (error) {
    if (error instanceof LocalBackendError) throw error;
    fail("local_backend_replacement_intent_unavailable", { cause: error });
  } finally {
    if (descriptor !== undefined) closeSync(descriptor);
    try {
      retryWhileHeld(() => unlinkSync(temporary));
    } catch (error) {
      if (error?.code !== "ENOENT") {
        fail("local_backend_replacement_intent_unavailable", { cause: error });
      }
    }
  }
  persisted = readIntent(path);
  if (persisted === null || !same(persisted.target, intent.target)) fail("recovering");
  return persisted;
}

function generationProbeArguments(root, generation) {
  return ["await-generation-stopped", "--home", root, "--generation", generation, "--timeout-ms", "0"];
}

function classifyGenerationStatus(status) {
  return { 0: "stopped", [GENERATION_RUNNING_STATUS]: "running" }[status] ?? null;
}

/** What the lock of `generation` proves to `executable`, a control plane of
 * this CLI's own bundle: "stopped" when no process serves it, "running" when
 * one does, or null when it could not tell. */
function generationState({ executable, root, generation, environment }) {
  const result = spawnSync(
    executable,
    generationProbeArguments(root, generation),
    { encoding: "utf8", env: environment, maxBuffer: MAX_INTENT_BYTES, timeout: 5_000, windowsHide: true },
  );
  if (result.error) return null;
  return classifyGenerationStatus(result.status);
}

/** Async equivalent of `generationState` in an owned process group so a
 * terminated CLI does not leave `await-generation-stopped` running. Returns
 * `"unavailable"` when `executable` itself could not start, `"stopped"`,
 * `"running"`, or `null` when the probe timed out or exited unexpectedly. */
export async function probeGenerationState({ executable, root, generation, environment }) {
  const result = await runBoundedCommand(
    [executable, ...generationProbeArguments(root, generation)],
    { env: environment, maxCaptureBytes: MAX_INTENT_BYTES, timeoutMs: 5_000 },
  );
  if (result.kind === "success") return "stopped";
  if (result.kind === "nonzero" && result.signal === undefined) {
    return classifyGenerationStatus(result.code);
  }
  if (result.kind === "unavailable") return "unavailable";
  return null;
}

/** Runs `dure-control-plane preflight` in an owned process group and verifies
 * its typed receipt against the expected build, schema, and Hmux toolchain. */
export async function probeControlPlanePreflight({
  buildId,
  claudeArguments,
  descriptorSchemaVersion,
  environment,
  executable,
  hmuxIdentity,
  root,
}) {
  const result = await runBoundedCommand(
    [
      executable,
      "preflight",
      "--home",
      root,
      "--hmux-bin",
      hmuxIdentity.executablePath,
      "--hmux-runtime-bin",
      hmuxIdentity.runtimeExecutablePath,
      "--hmux-discovery-root",
      hmuxIdentity.discoveryRoot,
      ...claudeArguments,
    ],
    { env: environment, maxCaptureBytes: MAX_INTENT_BYTES, timeoutMs: 5_000 },
  );
  let receipt;
  try {
    receipt = JSON.parse(result.stdout);
  } catch {}
  if (
    result.kind !== "success" ||
    !receipt ||
    Object.keys(receipt).length !== 5 ||
    receipt.schemaVersion !== 1 ||
    receipt.kind !== "dure.control_plane.preflight" ||
    receipt.buildId !== buildId ||
    receipt.descriptorSchemaVersion !== descriptorSchemaVersion ||
    !isDeepStrictEqual(receipt.hmuxIdentity, hmuxIdentity)
  ) {
    fail("cli_update_required", { cause: result.message ? new Error(result.message) : undefined });
  }
}

/** Whether `target` is a newer Dure than `other`, by control-plane build, then
 * by release. */
function newerTarget(target, other) {
  const [sequence, otherSequence] = [target, other].map(({ buildId }) => controlPlaneBuildSequence(buildId));
  if (sequence !== otherSequence) return sequence > otherSequence;
  const [release, otherRelease] = [target, other].map(
    ({ controlPlaneIdentity }) => installedRelease(controlPlaneIdentity.executablePath));
  return comparePackageVersions(release, otherRelease) > 0;
}

export function ensureLocalBackendReplacementIntent({
  root,
  sourceDescriptor,
  sourceGeneration,
  targetBuildId,
  targetControlPlaneIdentity,
  targetHmuxIdentity,
  allowDowngrade = false,
  executable = targetControlPlaneIdentity.executablePath,
  environment,
  now = Date.now,
}) {
  if (sourceDescriptor.generation !== sourceGeneration) {
    fail("local_backend_replacement_intent_conflict");
  }
  assertBuildDirection(sourceDescriptor.buildId ?? null, targetBuildId);
  if (!allowDowngrade) {
    assertReleaseDirection(sourceDescriptor, targetBuildId, targetControlPlaneIdentity);
  }
  const target = targetEndpoint(
    sourceGeneration,
    targetBuildId,
    targetControlPlaneIdentity,
    targetHmuxIdentity,
  );
  const intent = parseIntent(
    JSON.stringify({
      schemaVersion: 1,
      kind: INTENT_KIND,
      source: sourceEndpoint(sourceDescriptor),
      target,
      createdAtMs: now(),
    }),
  );
  return writeIntent(root, intent, { executable, environment });
}

export function replacementIntentForDescriptor({
  root,
  sourceGeneration,
  targetDescriptor,
  targetBuildId,
  targetControlPlaneIdentity,
  targetHmuxIdentity,
  running = true,
}) {
  const expectedTarget = targetEndpoint(
    sourceGeneration,
    targetBuildId,
    targetControlPlaneIdentity,
    targetHmuxIdentity,
  );
  if (targetDescriptor.generation !== expectedTarget.generation) return null;
  const path = intentPath(root, sourceGeneration, { create: false });
  if (path === null) return null;
  const source = readOwnerSource(path);
  if (source === null) return null;
  const intent = parseIntent(source);
  const matchesTarget = running ? same : sameTargetInstallation;
  const matchesHmux = running ? same : sameInstallation;
  if (
    intent.source.generation !== sourceGeneration ||
    !matchesTarget(intent.target, expectedTarget) ||
    targetDescriptor.buildId !== intent.target.buildId ||
    !descriptorControlPlaneIdentityMatches(
      targetDescriptor,
      intent.target.controlPlaneIdentity,
      { running },
    ) ||
    !matchesHmux(descriptorHmuxIdentity(targetDescriptor), intent.target.hmuxIdentity)
  ) {
    return null;
  }
  return intent;
}

/**
 * Puts the staged target of `intent` in its source's place: the target's
 * control plane checks the intent and switches the descriptor under its
 * transition lock. A source that did not answer can't be told to stop after
 * the switch, so `requireSourceStopped` lets it switch only while the source's
 * generation lock proves that no process serves it (#1995). Any failure leaves
 * the source in place and reads as `recovering`.
 */
export function activateStagedTarget({
  executable,
  root,
  intent,
  requireSourceStopped,
  environment,
}) {
  const activation = spawnSync(
    executable,
    [
      "activate-staged",
      "--home",
      root,
      "--source-generation",
      intent.source.generation,
      "--target-generation",
      intent.target.generation,
      ...(requireSourceStopped ? ["--require-source-stopped"] : []),
    ],
    {
      encoding: "utf8",
      env: environment,
      maxBuffer: MAX_INTENT_BYTES,
      timeout: 5_000,
      windowsHide: true,
    },
  );
  if (activation.error || activation.status !== 0) {
    const detail = activation.stderr?.trim() ?? "";
    fail("recovering", {
      previousRunning: activation.status === GENERATION_RUNNING_STATUS,
      cause:
        activation.error ??
        new Error(
          detail ||
            `control-plane activation exited with status ${activation.status}`,
        ),
    });
  }
}
