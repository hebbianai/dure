import { createHash, randomUUID } from "node:crypto";
import {
  closeSync,
  constants as fsConstants,
  existsSync,
  fstatSync,
  fsyncSync,
  linkSync,
  lstatSync,
  mkdirSync,
  openSync,
  unlinkSync,
  writeSync,
} from "node:fs";
import { isAbsolute, join } from "node:path";
import { isDeepStrictEqual } from "node:util";
import { boundedText, exactKeys, record } from "./contracts/wire-validation.mjs";
import { readVerifiedDescriptorText } from "./fd-verified-read.mjs";
import { LocalBackendError } from "./local-backend-error.mjs";
import {
  LOCAL_EXECUTABLE_IDENTITY_KEYS,
  parseLocalExecutableIdentity,
  sameInstallation,
} from "./local-backend-executable-identity.mjs";
import {
  GENERATION_RUNNING_STATUS,
  SERVICE_ANSWER_MS,
  SERVICE_POLL_MS,
  SERVICE_STOP_ANSWER_MS,
  wait,
} from "./local-backend-service-wait.mjs";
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
  if (
    !stat.isDirectory() ||
    stat.isSymbolicLink() ||
    (stat.mode & 0o077n) !== 0n ||
    (typeof process.getuid === "function" &&
      stat.uid !== BigInt(process.getuid()))
  ) {
    fail("local_backend_replacement_intent_unsafe");
  }
}

function syncDirectory(path) {
  const descriptor = openSync(
    path,
    fsConstants.O_RDONLY | (fsConstants.O_CLOEXEC ?? 0),
  );
  try {
    fsyncSync(descriptor);
  } finally {
    closeSync(descriptor);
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
  let descriptor;
  try {
    descriptor = openSync(
      path,
      fsConstants.O_RDONLY |
        (fsConstants.O_NOFOLLOW ?? 0) |
        (fsConstants.O_CLOEXEC ?? 0),
    );
    const before = fstatSync(descriptor, { bigint: true });
    if (
      !before.isFile() ||
      before.size < 1n ||
      before.size > BigInt(MAX_INTENT_BYTES) ||
      (before.mode & 0o077n) !== 0n ||
      (typeof process.getuid === "function" &&
        before.uid !== BigInt(process.getuid()))
    ) {
      fail("local_backend_replacement_intent_unsafe");
    }
    const text = readVerifiedDescriptorText(descriptor, before);
    if (text === null) {
      fail("local_backend_replacement_intent_changed");
    }
    return text;
  } catch (error) {
    if (error instanceof LocalBackendError) throw error;
    if (error?.code === "ENOENT") return null;
    fail("local_backend_replacement_intent_unavailable", { cause: error });
  } finally {
    if (descriptor !== undefined) closeSync(descriptor);
  }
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
    !isAbsolute(value.discoveryRoot) ||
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

function descriptorControlPlaneIdentityMatches(descriptor, identity) {
  return (
    descriptor.controlPlaneIdentity === undefined ||
    same(descriptor.controlPlaneIdentity, identity)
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
  const digest = createHash("sha256")
    .update(
      JSON.stringify({
        schemaVersion: 1,
        sourceGeneration,
        target: targetIdentity,
      }),
    )
    .digest("hex");
  return {
    generation: `local-v1-${digest.slice(0, 32)}`,
    ...targetIdentity,
  };
}

function same(left, right) {
  return isDeepStrictEqual(left, right);
}

function writeIntent(root, intent) {
  const directory = intentDirectory(root);
  const path = join(directory, `${intent.source.generation}.json`);
  const source = `${JSON.stringify(intent, null, 2)}\n`;
  const temporary = join(directory, `.replacement-${randomUUID()}.tmp`);
  let descriptor;
  try {
    descriptor = openSync(temporary, "wx", 0o600);
    writeSync(descriptor, source);
    fsyncSync(descriptor);
    closeSync(descriptor);
    descriptor = undefined;
    try {
      linkSync(temporary, path);
      syncDirectory(directory);
    } catch (error) {
      if (error?.code !== "EEXIST") throw error;
    }
  } catch (error) {
    if (error instanceof LocalBackendError) throw error;
    fail("local_backend_replacement_intent_unavailable", { cause: error });
  } finally {
    if (descriptor !== undefined) closeSync(descriptor);
    try {
      unlinkSync(temporary);
    } catch (error) {
      if (error?.code !== "ENOENT") {
        fail("local_backend_replacement_intent_unavailable", { cause: error });
      }
    }
  }
  const persisted = parseIntent(readOwnerSource(path));
  if (!same(persisted.source, intent.source) || !same(persisted.target, intent.target)) {
    fail("local_backend_replacement_intent_conflict");
  }
  return persisted;
}

function retireObservedDowngradeIntent(root, desired) {
  const path = intentPath(root, desired.source.generation, { create: false });
  if (path === null) return;
  const source = readOwnerSource(path);
  if (source === null) return;
  const persisted = parseIntent(source);
  if (same(persisted.source, desired.source) && same(persisted.target, desired.target)) {
    return;
  }
  const sourceSequence = controlPlaneBuildSequence(persisted.source.buildId);
  const persistedTargetSequence = controlPlaneBuildSequence(
    persisted.target.buildId,
  );
  const desiredTargetSequence = controlPlaneBuildSequence(desired.target.buildId);
  if (
    !same(persisted.source, desired.source) ||
    sourceSequence === null ||
    persistedTargetSequence === null ||
    desiredTargetSequence === null ||
    persistedTargetSequence >= sourceSequence ||
    desiredTargetSequence < sourceSequence
  ) {
    return;
  }
  removeLocalBackendReplacementIntent(
    root,
    persisted.source.generation,
    persisted.target.generation,
  );
}

export function ensureLocalBackendReplacementIntent({
  root,
  sourceDescriptor,
  sourceGeneration,
  sourceObservation = null,
  targetBuildId,
  targetControlPlaneIdentity,
  targetHmuxIdentity,
  allowDowngrade = false,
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
  if (sourceObservation !== null) {
    if (
      !record(sourceObservation) ||
      sourceObservation.id !== sourceDescriptor.backendId ||
      sourceObservation.generation !== sourceGeneration
    ) {
      fail("local_backend_replacement_intent_conflict");
    }
    retireObservedDowngradeIntent(root, intent);
  }
  return writeIntent(root, intent);
}

export function replacementIntentForDescriptor({
  root,
  sourceGeneration,
  targetDescriptor,
  targetBuildId,
  targetControlPlaneIdentity,
  targetHmuxIdentity,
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
  if (
    intent.source.generation !== sourceGeneration ||
    !same(intent.target, expectedTarget) ||
    targetDescriptor.buildId !== intent.target.buildId ||
    !descriptorControlPlaneIdentityMatches(
      targetDescriptor,
      intent.target.controlPlaneIdentity,
    ) ||
    !same(descriptorHmuxIdentity(targetDescriptor), intent.target.hmuxIdentity)
  ) {
    return null;
  }
  return intent;
}

function persistedReplacementIntentForDescriptor({
  root,
  sourceGeneration,
  targetDescriptor,
}) {
  const path = intentPath(root, sourceGeneration, { create: false });
  if (path === null) return null;
  const source = readOwnerSource(path);
  if (source === null) return null;
  const intent = parseIntent(source);
  if (
    intent.source.generation !== sourceGeneration ||
    intent.target.generation !== targetDescriptor.generation ||
    !descriptorControlPlaneIdentityMatches(
      targetDescriptor,
      intent.target.controlPlaneIdentity,
    ) ||
    !same(descriptorHmuxIdentity(targetDescriptor), intent.target.hmuxIdentity)
  ) {
    return null;
  }
  return intent;
}

export function localBackendReplacementIntentExists(root, sourceGeneration) {
  const path = intentPath(root, sourceGeneration, { create: false });
  return path !== null && readOwnerSource(path) !== null;
}

/** Whether the replacement `descriptor` came from may not be finished: its new
 * backend then refuses every change, though it answers. */
export function replacementPending(descriptor, root) {
  const source = descriptor.activationSourceGeneration;
  return Boolean(source) &&
    (localBackendReplacementIntentExists(root, source) || existsSync(replacedDescriptorPath(root, source)));
}

/** Puts back the intent of a replacement that an older CLI took for finished
 * because the source was silent, so that it is finished the usual way. */
export function restoreReplacementIntent({ root, readReplaced, targetDescriptor }) {
  const sourceGeneration = targetDescriptor.activationSourceGeneration;
  const path = replacedDescriptorPath(root, sourceGeneration);
  if (localBackendReplacementIntentExists(root, sourceGeneration) || !existsSync(path)) return;
  let sourceDescriptor;
  try {
    sourceDescriptor = readReplaced(path);
  } catch {
    // The new backend removes it, whatever it holds, once it is in charge.
    return;
  }
  if (sourceDescriptor?.generation !== sourceGeneration) return;
  ensureLocalBackendReplacementIntent({
    root,
    sourceDescriptor,
    sourceGeneration,
    targetBuildId: targetDescriptor.buildId,
    targetControlPlaneIdentity: targetDescriptor.controlPlaneIdentity,
    targetHmuxIdentity: descriptorHmuxIdentity(targetDescriptor),
    allowDowngrade: true,
  });
}

export function replacementIntentForVerifiedDescriptor({
  root,
  sourceGeneration,
  targetDescriptor,
  observedTargetBuildId,
}) {
  const intent = persistedReplacementIntentForDescriptor({
    root,
    sourceGeneration,
    targetDescriptor,
  });
  if (
    !intent ||
    intent.source.generation !== sourceGeneration ||
    intent.target.buildId === observedTargetBuildId ||
    targetDescriptor.buildId !== observedTargetBuildId
  ) {
    return null;
  }
  return intent;
}

export function replacementConfirmationForDescriptor({
  root,
  sourceGeneration,
  targetDescriptor,
  targetBuildId,
  targetControlPlaneIdentity,
  targetHmuxIdentity,
}) {
  const persistedIntent = persistedReplacementIntentForDescriptor({
    root,
    sourceGeneration,
    targetDescriptor,
  });
  if (
    persistedIntent &&
    targetDescriptor.buildId === persistedIntent.target.buildId
  ) {
    return {
      intent: persistedIntent,
      observedTargetBuildId: targetDescriptor.buildId,
    };
  }
  const intent = replacementIntentForDescriptor({
    root,
    sourceGeneration,
    targetDescriptor,
    targetBuildId,
    targetControlPlaneIdentity,
    targetHmuxIdentity,
  });
  if (intent) {
    return { intent, observedTargetBuildId: targetDescriptor.buildId };
  }
  const verifiedIntent = replacementIntentForVerifiedDescriptor({
    root,
    sourceGeneration,
    targetDescriptor,
    observedTargetBuildId: targetDescriptor.buildId,
  });
  if (
    !verifiedIntent ||
    targetDescriptor.buildId !== targetBuildId ||
    !same(
      verifiedIntent.target.controlPlaneIdentity,
      targetControlPlaneIdentity,
    ) ||
    !same(verifiedIntent.target.hmuxIdentity, targetHmuxIdentity)
  ) {
    return null;
  }
  return {
    intent: verifiedIntent,
    observedTargetBuildId: targetDescriptor.buildId,
  };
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

/** How long a source told to stop has to fall silent, and then to end. An
 * attempt that waits longer leaves the replacement open, and the next
 * attempt waits again. */
const SOURCE_SILENCE_TIMEOUT_MS = 2_000;
const SOURCE_STOP_TIMEOUT_MS = 10_000;

/**
 * Whether the source told to stop is `gone`. One that still `answers` has not
 * stopped. One that went silent may still run: one that acknowledged the stop
 * and then hung keeps running beside its successor (#1995). So `executable`,
 * a control plane of this CLI's own bundle, must then prove its process ended
 * by taking its generation lock: `gone`, `running`, or `unknown` when it
 * could not say.
 */
export async function sourceGone({ answers, ...proof }) {
  const deadline = Date.now() + SOURCE_SILENCE_TIMEOUT_MS;
  do {
    if (Date.now() >= deadline) return "answers";
    await wait(SERVICE_POLL_MS);
  } while (await answers());
  return sourceStopped(proof);
}

/**
 * Tells the source whose place was taken to stop, and returns once it is gone.
 * It is always told: one whose answer this CLI can't take seems silent and
 * still runs. One silent to both questions leaves only its lock to say whether
 * it ended.
 */
export async function stopSource({ answers, requestStop, ...proof }) {
  let heard = Boolean(await answers());
  let deliveryError;
  try {
    const response = await requestStop(heard ? SERVICE_STOP_ANSWER_MS : SERVICE_ANSWER_MS);
    if (response.result?.status !== "stopping") fail("local_backend_upgrade_rejected");
    heard = true;
  } catch (error) {
    if (error instanceof LocalBackendError) throw error;
    deliveryError = error;
  }
  const source = heard ? await sourceGone({ answers, ...proof }) : sourceStopped(proof);
  if (source !== "gone") {
    fail("local_backend_upgrade_rejected", { cause: deliveryError, previousRunning: source === "running" });
  }
}

function sourceStopped({ executable, root, generation, environment }) {
  const result = spawnSync(
    executable,
    [
      "await-generation-stopped",
      "--home",
      root,
      "--generation",
      generation,
      "--timeout-ms",
      String(SOURCE_STOP_TIMEOUT_MS),
    ],
    {
      encoding: "utf8",
      env: environment,
      maxBuffer: MAX_INTENT_BYTES,
      timeout: SOURCE_STOP_TIMEOUT_MS + 5_000,
      windowsHide: true,
    },
  );
  if (!result.error && result.status === 0) return "gone";
  // Any other failure proves nothing about the source.
  return result.status === GENERATION_RUNNING_STATUS ? "running" : "unknown";
}

/** Where the switch keeps the source's descriptor, which identifies its process
 * if it hangs (previous_backend.rs). The new backend removes it once it is in
 * charge, so without an intent it says that an older CLI dropped that early. */
function replacedDescriptorPath(root, sourceGeneration) {
  return join(root, "backend", `control-plane.${sourceGeneration}.replaced.json`);
}

/** It goes with the intent, so first: an intent is what leads here again. */
function removeReplacedDescriptor(root, sourceGeneration) {
  try {
    unlinkSync(replacedDescriptorPath(root, sourceGeneration));
  } catch (error) {
    if (error?.code !== "ENOENT") throw error;
  }
}

export function removeLocalBackendReplacementIntent(
  root,
  sourceGeneration,
  targetGeneration,
) {
  const path = intentPath(root, sourceGeneration, { create: false });
  if (path === null) return;
  const source = readOwnerSource(path);
  if (source === null) return;
  const intent = parseIntent(source);
  if (
    intent.source.generation !== sourceGeneration ||
    intent.target.generation !== targetGeneration
  ) {
    return;
  }
  try {
    removeReplacedDescriptor(root, sourceGeneration);
    unlinkSync(path);
    const directory = intentDirectory(root, { create: false });
    if (directory !== null) syncDirectory(directory);
  } catch (error) {
    if (error?.code !== "ENOENT") {
      fail("local_backend_replacement_intent_unavailable", { cause: error });
    }
  }
}
