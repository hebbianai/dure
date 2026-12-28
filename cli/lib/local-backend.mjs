import { ownerDirectory, realPath, regularProgram, retryWhileHeld, syncDirectory } from "./owner-file.mjs";
import { absoluteProgramPath, controlPlaneProgram, environmentValue, isProgramPath, programCandidates } from "./program-launch.mjs";
import { runBoundedCommand } from "./bounded-command.mjs";
import { createHash, randomUUID } from "node:crypto";
import {
  accessSync,
  closeSync,
  constants as fsConstants,
  fsyncSync,
  lstatSync,
  linkSync,
  mkdirSync,
  openSync,
  readFileSync,
  renameSync,
  statSync,
  unlinkSync,
  writeSync,
} from "node:fs";
import {
  basename,
  dirname,
  join,
  resolve,
} from "node:path";
import { isDeepStrictEqual } from "node:util";
import {
  BACKEND_PROFILES_FILE,
  BACKEND_PROFILES_KIND,
  BACKEND_PROFILES_SCHEMA_VERSION,
  MAX_BACKEND_PROFILES_READ_BYTES,
  BackendProfileError,
  appHome,
  localEndpointSupported,
  loadBackendProfiles,
  parseBackendProfiles,
  selectBackendProfile,
} from "./backend-profiles.mjs";
import { createPrivateFolder, ensureAppRoot } from "./app-control-location.mjs";
import { requestPastAdmission } from "./backend-admission.mjs";
import { BackendTransportError, noAnswer } from "./backend-transport-error.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import {
  ClaudeStructuredRuntimeBundleError,
  claudeStructuredRuntimeArguments,
  resolveBundledClaudeStructuredRuntime,
} from "./claude-structured-runtime.mjs";
import {
  CONTROL_PLANE_BUILD_ID,
  CONTROL_PLANE_CAPABILITIES as LOCAL_CAPABILITIES,
  ControlPlaneContractError,
  currentControlPlaneBundleIdentity,
} from "./control-plane-contract.mjs";
import { hmuxCommand } from "./hmux-command.mjs";
import { HUB_LAUNCH_REASON_ENVIRONMENT } from "./hub-run-records.mjs";
import { appThatStartedItIsGone, noteAppStart } from "./local-backend-app-start.mjs";
import { localBackendServiceEnvironment, localBackendServiceWorkingDirectory } from "./local-backend-environment.mjs";
import { LocalBackendError, bundleRuntimeError } from "./local-backend-error.mjs";
import { identityPath, parseLocalExecutableIdentity } from "./local-backend-executable-identity.mjs";
import {
  LOCAL_BACKEND_ID,
  LOCAL_PROFILE_ID,
  profileForDescriptor,
  readPastSwitch,
  recordCanonicalLocalProfile,
  servedProfile,
} from "./local-backend-profile.mjs";
import { readOwnerFile } from "./owner-file-read.mjs";
import {
  ALREADY_RUNNING,
  SERVICE_ANSWER_MS,
  spawnService,
  startFailure,
  untilServiceReady,
} from "./local-backend-service-wait.mjs";
import {
  activateStagedTarget,
  controlPlaneBuildSequence,
  descriptorRecordsInstallation,
  descriptorRecordsPayload,
  ensureLocalBackendReplacementIntent,
  probeGenerationState,
  replacementIntentForDescriptor,
} from "./local-backend-replacement.mjs";
import { untilTakenOver, waitsForACli } from "./local-backend-take-over.mjs";
import { currentChannelLauncher } from "./runtime-diagnostics.mjs";

export { syncDirectory };

const DESCRIPTOR_FILE = "control-plane.json";
const MAX_DESCRIPTOR_BYTES = 16 * 1024;
const CURRENT_DESCRIPTOR_SCHEMA_VERSION = 5;
const GENERATION_SOCKET_DESCRIPTOR_SCHEMA_VERSION = 3;
const EXECUTABLE_IDENTITY_DESCRIPTOR_SCHEMA_VERSION = 4;

function generationSocketName(generation) {
  const key = createHash("sha256").update(String(generation)).digest("hex").slice(0, 32);
  return `cp.${key}.sock`;
}

function legacyGenerationSocketPath(root, generation) {
  return join(root, "backend", generationSocketName(generation));
}

function backendRuntimeRoot(root) {
  const effectiveUserId = process.geteuid?.() ?? process.getuid?.();
  if (!Number.isSafeInteger(effectiveUserId) || effectiveUserId < 0) {
    fail("local_backend_root_unsafe");
  }
  const durableRoot = join(root, "backend");
  const key = createHash("sha256")
    .update(durableRoot)
    .digest("hex")
    .slice(0, 16);
  return join("/tmp", `d.${effectiveUserId}`, `b.${key}`);
}

function generationSocketPath(root, generation) {
  return join(backendRuntimeRoot(root), generationSocketName(generation));
}

export function validDescriptorSocket(root, { generation, schemaVersion, socketPath }, platform = process.platform) {
  if (platform === "win32") {
    return schemaVersion === CURRENT_DESCRIPTOR_SCHEMA_VERSION &&
      localEndpointSupported({ kind: "windows_named_pipe", name: socketPath }, platform);
  }
  if (schemaVersion <= 2) return socketPath === join(root, "backend", "control-plane.sock");
  return socketPath === (schemaVersion <= EXECUTABLE_IDENTITY_DESCRIPTOR_SCHEMA_VERSION
    ? legacyGenerationSocketPath(root, generation) : generationSocketPath(root, generation));
}

export function descriptorDatabasePath(root) {
  return join(root, "backend", "application-state.sqlite3");
}

function candidateDescriptorPath(root, generation) {
  return join(
    root,
    "backend",
    `control-plane.${generation}.candidate.json`,
  );
}

function managedLocalSocketPath(root, endpoint, generation) {
  if (process.platform === "win32") return localEndpointSupported(endpoint);
  return endpoint?.kind === "unix_socket" && [
    join(root, "backend", "control-plane.sock"),
    legacyGenerationSocketPath(root, generation),
    generationSocketPath(root, generation),
  ].includes(endpoint.path);
}

function fail(code, options) {
  throw new LocalBackendError(code, options);
}

/** The local hub's durable root: <DURE_HOME>/backend. */
export function localBackendRoot(environment = process.env) {
  return join(appHome(environment), "backend");
}

function assertOwnerDirectory(path, failureCode = "local_backend_root_unsafe", required = true) {
  const stat = lstatSync(path, { bigint: true, throwIfNoEntry: required });
  if (stat && !ownerDirectory(stat)) fail(failureCode);
}

function ensureHome(environment) {
  const root = appHome(environment);
  try { ensureAppRoot(root); } catch (error) { fail("local_backend_root_unsafe", { cause: error }); }
  assertOwnerDirectory(root); // the backend's own admission on top: no link, owner-only
  return process.platform === "win32" ? realPath(root) : root;
}

function parseDescriptor(source, root) {
  let value;
  try {
    value = JSON.parse(source);
  } catch {
    fail("local_backend_descriptor_invalid");
  }
  const expectedKeys = new Set([
    "schemaVersion",
    "backendId",
    "buildId",
    "generation",
    "activationSourceGeneration",
    "socketPath",
    "databasePath",
    "controlPlaneIdentity",
    "hmuxExecutablePath",
    "hmuxExecutableDevice",
    "hmuxExecutableInode",
    "hmuxExecutableSize",
    "hmuxExecutableModified",
    "hmuxExecutableSha256",
    "hmuxRuntimeExecutablePath",
    "hmuxRuntimeExecutableDevice",
    "hmuxRuntimeExecutableInode",
    "hmuxRuntimeExecutableSize",
    "hmuxRuntimeExecutableModified",
    "hmuxRuntimeExecutableSha256",
    "hmuxDiscoveryRoot",
    "hmuxDiscoveryDevice",
    "hmuxDiscoveryInode",
    "processId",
    "observedAtMs",
  ]);
  if (
    !value ||
    typeof value !== "object" ||
    Array.isArray(value) ||
    Object.keys(value).some((key) => !expectedKeys.has(key)) ||
    ![
      1,
      2,
      GENERATION_SOCKET_DESCRIPTOR_SCHEMA_VERSION,
      EXECUTABLE_IDENTITY_DESCRIPTOR_SCHEMA_VERSION,
      CURRENT_DESCRIPTOR_SCHEMA_VERSION,
    ].includes(value.schemaVersion) ||
    value.backendId !== LOCAL_BACKEND_ID ||
    (value.buildId !== undefined && typeof value.buildId !== "string") ||
    typeof value.generation !== "string" ||
    !/^local-v1-[a-f0-9]{32}$/.test(value.generation) ||
    (value.activationSourceGeneration !== undefined &&
      (![3, 4, CURRENT_DESCRIPTOR_SCHEMA_VERSION].includes(value.schemaVersion) ||
        !/^local-v1-[a-f0-9]{32}$/.test(value.activationSourceGeneration) ||
        value.activationSourceGeneration === value.generation)) ||
    !validDescriptorSocket(root, value) ||
    value.databasePath !== descriptorDatabasePath(root) ||
    !Number.isSafeInteger(value.processId) ||
    value.processId < 1 ||
    !Number.isSafeInteger(value.observedAtMs) ||
    value.observedAtMs < 0
  ) {
    fail("local_backend_descriptor_invalid");
  }
  const executableIdentityValues = [
    value.hmuxExecutablePath,
    value.hmuxExecutableDevice,
    value.hmuxExecutableInode,
    value.hmuxExecutableSize,
    value.hmuxExecutableModified,
    value.hmuxExecutableSha256,
  ];
  const runtimeIdentityValues = [
    value.hmuxRuntimeExecutablePath,
    value.hmuxRuntimeExecutableDevice,
    value.hmuxRuntimeExecutableInode,
    value.hmuxRuntimeExecutableSize,
    value.hmuxRuntimeExecutableModified,
    value.hmuxRuntimeExecutableSha256,
  ];
  const discoveryIdentityValues = [
    value.hmuxDiscoveryRoot,
    value.hmuxDiscoveryDevice,
    value.hmuxDiscoveryInode,
  ];
  const validExecutableIdentity = (entries) =>
    identityPath(entries[0]) &&
    entries
      .slice(1)
      .every((entry) => typeof entry === "string" && entry.length > 0);
  const identityAbsent = [
    ...executableIdentityValues,
    ...runtimeIdentityValues,
    ...discoveryIdentityValues,
  ].every((entry) => entry === undefined);
  const discoveryIdentityValid =
    identityPath(discoveryIdentityValues[0]) &&
    discoveryIdentityValues
      .slice(1)
      .every((entry) => typeof entry === "string" && entry.length > 0);
  const fullIdentity =
    validExecutableIdentity(executableIdentityValues) &&
    validExecutableIdentity(runtimeIdentityValues) &&
    discoveryIdentityValid;
  const controlPlaneIdentityValid =
    parseLocalExecutableIdentity(value.controlPlaneIdentity) !== null;
  const controlPlaneIdentityInvalid =
    [
      EXECUTABLE_IDENTITY_DESCRIPTOR_SCHEMA_VERSION,
      CURRENT_DESCRIPTOR_SCHEMA_VERSION,
    ].includes(value.schemaVersion)
      ? controlPlaneBuildSequence(value.buildId) === null ||
        !controlPlaneIdentityValid
      : value.controlPlaneIdentity !== undefined;
  // v21 pinned only the query CLI. Accept it solely as a source for the
  // journaled replacement into the complete v22 toolchain identity.
  const upgradeableLegacyIdentity =
    value.buildId !== CONTROL_PLANE_BUILD_ID &&
    validExecutableIdentity(executableIdentityValues) &&
    runtimeIdentityValues.every((entry) => entry === undefined) &&
    discoveryIdentityValid;
  if (
    controlPlaneIdentityInvalid ||
    (value.buildId === CONTROL_PLANE_BUILD_ID && !fullIdentity) ||
    (!identityAbsent && !fullIdentity && !upgradeableLegacyIdentity)
  ) {
    fail("local_backend_descriptor_invalid");
  }
  return value;
}

function readDescriptorAt(path, root) {
  if (process.platform === "win32") assertOwnerDirectory(dirname(path), undefined, false);
  const source = readOwnerFile(path, MAX_DESCRIPTOR_BYTES);
  return source === null ? null : parseDescriptor(source, root);
}

function readDescriptor(root) {
  return readDescriptorAt(join(root, "backend", DESCRIPTOR_FILE), root);
}

function readCandidateDescriptor(root, generation) {
  return readDescriptorAt(candidateDescriptorPath(root, generation), root);
}

function catalogSource(profile) {
  return `${JSON.stringify({
    schemaVersion: BACKEND_PROFILES_SCHEMA_VERSION,
    kind: BACKEND_PROFILES_KIND,
    profiles: [profile],
  }, null, 2)}\n`;
}

function writeMissingCatalog(root, profile) {
  const path = join(root, BACKEND_PROFILES_FILE);
  const temporary = join(
    root,
    `.backend-profiles-${randomUUID()}.tmp`,
  );
  let descriptor;
  try {
    descriptor = openSync(temporary, "wx", 0o600);
    writeSync(descriptor, catalogSource(profile));
    fsyncSync(descriptor);
    closeSync(descriptor);
    descriptor = undefined;
    try {
      linkSync(temporary, path);
    } catch (error) {
      if (error?.code !== "EEXIST") throw error;
    }
    syncDirectory(root);
  } finally {
    if (descriptor !== undefined) closeSync(descriptor);
    try {
      retryWhileHeld(() => unlinkSync(temporary));
    } catch (error) {
      if (error?.code !== "ENOENT") throw error;
    }
  }
}

/** Atomically replace one owner-only Dure state file, refusing if it changed
 * since `expectedSource` was read (`null` means it must still be absent). */
export function replaceOwnerStateFile(path, source, expectedSource) {
  const root = dirname(path);
  const temporary = join(root, `.${basename(path, ".json")}-${randomUUID()}.tmp`);
  let descriptor;
  try {
    descriptor = openSync(temporary, "wx", 0o600);
    writeSync(descriptor, source);
    fsyncSync(descriptor);
    closeSync(descriptor);
    descriptor = undefined;
    retryWhileHeld(() => {
      if (readOwnerFile(path, MAX_BACKEND_PROFILES_READ_BYTES) !== expectedSource) {
        fail("local_backend_catalog_changed");
      }
      renameSync(temporary, path);
    });
    syncDirectory(root);
  } finally {
    if (descriptor !== undefined) closeSync(descriptor);
    try {
      retryWhileHeld(() => unlinkSync(temporary));
    } catch (error) {
      if (error?.code !== "ENOENT") throw error;
    }
  }
}

export function resolveLocalBackendExecutable(cliScriptPath, environment = process.env, platform = process.platform) {
  const program = controlPlaneProgram(environment, platform, cliScriptPath);
  if (!program) fail("local_backend_executable_invalid");
  return program;
}

function executableIdentity(
  requested,
  environment,
  failureCode = "local_backend_hmux_executable_invalid",
) {
  const executable = resolveExecutablePath(requested, environment, failureCode);
  return {
    executablePath: executable.path,
    executableDevice: executable.metadata.dev.toString(),
    executableInode: executable.metadata.ino.toString(),
    executableSize: executable.metadata.size.toString(),
    executableModified: `${executable.metadata.mtimeNs / 1_000_000_000n}:${executable.metadata.mtimeNs % 1_000_000_000n}`,
    executableSha256: createHash("sha256")
      .update(readFileSync(executable.path))
      .digest("hex"),
  };
}

function controlPlaneIdentityAt(executablePath, environment) {
  return executableIdentity(executablePath, environment, "local_backend_executable_missing");
}

function resolveControlPlaneIdentity(cliScriptPath, environment) {
  const executablePath = resolveLocalBackendExecutable(cliScriptPath, environment);
  return controlPlaneIdentityAt(executablePath, environment);
}

function validateControlPlaneIdentity(identity, environment) {
  const observed = controlPlaneIdentityAt(identity.executablePath, environment);
  if (JSON.stringify(observed) !== JSON.stringify(identity)) {
    fail("local_backend_executable_changed");
  }
  return observed;
}

function validateRecordedInstallation(descriptor, controlPlane, hmux, state) {
  if (!descriptorRecordsInstallation(descriptor, controlPlane, hmux, state)) {
    fail("local_backend_executable_changed");
  }
}

function validateControlPlaneContract(identity, environment) {
  const executable = validateControlPlaneIdentity(identity, environment);
  try {
    const receipt = currentControlPlaneBundleIdentity(
      executable.executablePath,
      { environment },
    );
    validateControlPlaneIdentity(identity, environment);
    return receipt;
  } catch (error) {
    if (!(error instanceof ControlPlaneContractError)) throw error;
    if (error.code === "control_plane_build_mismatch") {
      fail("local_backend_control_plane_build_mismatch", { cause: error });
    }
    if (error.code === "control_plane_capabilities_mismatch") {
      fail("local_backend_control_plane_capabilities_mismatch", {
        cause: error,
      });
    }
    fail("local_backend_control_plane_identity_invalid", { cause: error });
  }
}

async function validateControlPlanePreflight({
  claudeRuntime,
  controlPlaneIdentity,
  environment,
  hmuxIdentity,
  root,
}) {
  const executable = validateControlPlaneIdentity(
    controlPlaneIdentity,
    environment,
  ).executablePath;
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
      ...claudeStructuredRuntimeArguments(claudeRuntime),
    ],
    {
      env: environment,
      maxCaptureBytes: MAX_DESCRIPTOR_BYTES,
      timeoutMs: 5_000,
    },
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
    receipt.buildId !== CONTROL_PLANE_BUILD_ID ||
    receipt.descriptorSchemaVersion !== CURRENT_DESCRIPTOR_SCHEMA_VERSION ||
    !isDeepStrictEqual(receipt.hmuxIdentity, hmuxIdentity)
  ) {
    fail("cli_update_required", { cause: result.message ? new Error(result.message) : undefined });
  }
  validateControlPlaneIdentity(controlPlaneIdentity, environment);
}

function requestedHmuxExecutable(environment, cliScriptPath) {
  if (process.platform === "win32") return hmuxCommand(environment, process.platform, cliScriptPath);
  return (
    environment.DURE_HMUX_BIN ||
    (environment.HMUX_INSTALL_DIR
      ? join(environment.HMUX_INSTALL_DIR, "hmux")
      : "hmux")
  );
}

function requestedHmuxRuntimeExecutable(environment, hmuxExecutablePath, cliScriptPath) {
  return (
    environmentValue(environment, "DURE_HMUX_RUNTIME_BIN") ||
    environmentValue(environment, "HMUX_RUNTIME") ||
    environmentValue(environment, "HEBBIAN_HMUX_RUNTIME") ||
    join(
      dirname(process.platform === "win32" && cliScriptPath ? cliScriptPath : hmuxExecutablePath),
      process.platform === "win32" ? "hmux-runtime.exe" : "hmux-runtime",
    )
  );
}

function resolveExecutablePath(
  requested,
  environment,
  failureCode = "local_backend_hmux_executable_invalid",
) {
  const explicit = isProgramPath(requested);
  if (process.platform === "win32" && !explicit) fail(failureCode);
  const candidates = explicit
    ? [requested]
    : programCandidates(requested, { env: environment });
  for (const candidate of candidates) {
    try {
      if (process.platform !== "win32") accessSync(candidate, fsConstants.X_OK);
      else if (!regularProgram(lstatSync(candidate))) continue;
      const path = realPath(candidate);
      const metadata = statSync(path, { bigint: true });
      if (!regularProgram(metadata)) continue;
      if (metadata.size < 1n || metadata.size > 256n * 1024n * 1024n) continue;
      return { path, metadata };
    } catch {
      // Continue through the explicit PATH candidates without spawning `which`.
    }
  }
  fail(failureCode);
}

export function defaultHmuxDiscoveryRoot(environment) {
  return join(appHome(environment), "state", "hmux-hosts");
}

export function resolveHmuxToolchainIdentity(environment, cliScriptPath) {
  const executable = executableIdentity(
    requestedHmuxExecutable(environment, cliScriptPath),
    environment,
  );
  const runtime = executableIdentity(
    requestedHmuxRuntimeExecutable(environment, executable.executablePath, cliScriptPath),
    environment,
    "local_backend_hmux_runtime_executable_invalid",
  );
  const explicitRoot = environmentValue(environment, "HMUX_DISCOVERY_ROOT");
  if (explicitRoot !== undefined && explicitRoot === "") {
    fail("local_backend_hmux_discovery_root_invalid");
  }
  const requestedRoot = explicitRoot ?? defaultHmuxDiscoveryRoot(environment);
  if (!absoluteProgramPath(requestedRoot)) {
    fail("local_backend_hmux_discovery_root_invalid");
  }
  if (explicitRoot === undefined) {
    try { ensureAppRoot(appHome(environment)); } catch (error) { fail("local_backend_root_unsafe", { cause: error }); }
    try {
      if (process.platform === "win32") {
        assertOwnerDirectory(dirname(requestedRoot), "local_backend_hmux_discovery_root_invalid", false);
        // Hmux refuses a folder that only inherits its access.
        try { createPrivateFolder(requestedRoot); } catch (error) { if (error?.code !== "EEXIST") throw error; }
      } else {
        mkdirSync(requestedRoot, { recursive: true, mode: 0o700 });
      }
      assertOwnerDirectory(requestedRoot, "local_backend_hmux_discovery_root_invalid");
    } catch (error) {
      if (error instanceof LocalBackendError) throw error;
      fail("local_backend_hmux_discovery_root_invalid", { cause: error });
    }
  }
  let discoveryRoot;
  let discoveryMetadata;
  try {
    if (explicitRoot && process.platform === "win32") assertOwnerDirectory(requestedRoot, "local_backend_hmux_discovery_root_invalid");
    discoveryRoot = realPath(resolve(requestedRoot));
    discoveryMetadata = statSync(discoveryRoot, { bigint: true });
    if (!discoveryMetadata.isDirectory()) {
      fail("local_backend_hmux_discovery_root_invalid");
    }
  } catch (error) {
    if (error instanceof LocalBackendError) throw error;
    fail("local_backend_hmux_discovery_root_invalid", { cause: error });
  }
  return {
    ...executable,
    runtimeExecutablePath: runtime.executablePath,
    runtimeExecutableDevice: runtime.executableDevice,
    runtimeExecutableInode: runtime.executableInode,
    runtimeExecutableSize: runtime.executableSize,
    runtimeExecutableModified: runtime.executableModified,
    runtimeExecutableSha256: runtime.executableSha256,
    discoveryRoot,
    discoveryDevice: discoveryMetadata.dev.toString(),
    discoveryInode: discoveryMetadata.ino.toString(),
  };
}

async function pingObservation(descriptor, environment, deadlineMs = SERVICE_ANSWER_MS) {
  try {
    const response = await performBackendProfileRequest(
      profileForDescriptor(descriptor, []),
      {
        body: { schemaVersion: 1 },
        operation: "backend.ping",
      },
      { deadlineMs, environment },
    );
    return response.backend;
  } catch (error) {
    return noAnswer(error);
  }
}

// The Claude runtime the CLI bundle of `cliScriptPath` carries, or null for a
// source checkout. A bundle it refuses fails as what repairs it.
function bundledClaudeRuntime(root, cliScriptPath) {
  try {
    return resolveBundledClaudeStructuredRuntime({ appRoot: root, cliScriptPath });
  } catch (error) {
    if (!(error instanceof ClaudeStructuredRuntimeBundleError)) throw error;
    throw bundleRuntimeError(error);
  }
}

function claudeRuntimeForControlPlane({
  controlPlaneIdentity,
  currentControlPlaneIdentity,
  currentRuntime,
  root,
}) {
  if (
    isDeepStrictEqual(controlPlaneIdentity, currentControlPlaneIdentity)
  ) {
    return currentRuntime;
  }
  const cliScriptPath = join(
    dirname(controlPlaneIdentity.executablePath),
    "dure.mjs",
  );
  try {
    accessSync(cliScriptPath, fsConstants.R_OK);
  } catch {
    return currentRuntime;
  }
  return bundledClaudeRuntime(root, cliScriptPath);
}

function currentService(
  descriptor,
  observation,
  controlPlaneIdentity,
  hmuxIdentity,
  expectedBuildId = CONTROL_PLANE_BUILD_ID,
) {
  return (
    descriptor.buildId === expectedBuildId &&
    descriptorRecordsPayload(descriptor, controlPlaneIdentity, hmuxIdentity) &&
    Array.isArray(observation?.capabilities) &&
    observation.capabilities.length === LOCAL_CAPABILITIES.length &&
    observation.capabilities.every((capability) =>
      LOCAL_CAPABILITIES.includes(capability),
    )
  );
}

function currentServiceAuthority(
  descriptor,
  observation,
  controlPlaneIdentity,
  hmuxIdentity,
  state = { running: true },
) {
  return (
    currentService(
      descriptor,
      observation,
      controlPlaneIdentity,
      hmuxIdentity,
    ) &&
    descriptorRecordsInstallation(descriptor, controlPlaneIdentity, hmuxIdentity, state)
  );
}

// Starts a detached service; the result says whether it still runs.
function startService({
  activationSourceGeneration,
  claudeRuntime,
  controlPlaneIdentity,
  environment,
  generation,
  hmuxIdentity,
  launchReason,
  root,
  staged = false,
}) {
  const executable = validateControlPlaneIdentity(
    controlPlaneIdentity,
    environment,
  ).executablePath;
  const argv = [
    "serve",
    "--home",
    root,
    "--launch-executable",
    controlPlaneIdentity.executablePath,
    "--hmux-bin",
    hmuxIdentity.executablePath,
    "--hmux-runtime-bin",
    hmuxIdentity.runtimeExecutablePath,
    "--hmux-discovery-root",
    hmuxIdentity.discoveryRoot,
    ...claudeStructuredRuntimeArguments(claudeRuntime),
  ];
  if (generation) argv.push("--expected-generation", generation);
  if (activationSourceGeneration) {
    argv.push("--activation-source-generation", activationSourceGeneration);
  }
  if (staged) argv.push("--staged");
  let serviceEnvironment;
  try {
    serviceEnvironment = localBackendServiceEnvironment(environment);
  } catch (error) {
    fail("local_backend_login_environment_unavailable", { cause: error });
  }
  // The hub keeps this reason in its run record (`dure diagnostics` shows it)
  // and removes it from its own environment. An older hub ignores it.
  serviceEnvironment[HUB_LAUNCH_REASON_ENVIRONMENT] = launchReason ?? "unspecified";
  return noteAppStart(root, environment, spawnService(executable, argv, {
    cwd: localBackendServiceWorkingDirectory(environment), env: serviceEnvironment,
  }));
}

// The exact service that `read` describes (at `generation`, when given), once
// it answers with a descriptor that did not change during its handshake.
function waitForCurrentService(
  started, environment,
  read,
  generation,
  controlPlaneIdentity,
  hmuxIdentity,
  expectedBuildId = CONTROL_PLANE_BUILD_ID,
) {
  return untilServiceReady(started, async (remainingMs) => {
    const descriptor = read();
    if (!descriptor || (generation && descriptor.generation !== generation)) return null;
    const observation = await pingObservation(descriptor, environment, process.platform === "win32" ? Math.min(remainingMs(), SERVICE_ANSWER_MS) : undefined);
    const exact = observation &&
      currentService(descriptor, observation, controlPlaneIdentity, hmuxIdentity, expectedBuildId);
    return exact && isDeepStrictEqual(read(), descriptor) ? descriptor : null;
  });
}

// How a join fails while the owner is only slow to take it.
const NO_ANSWER_YET = new Set(["backend_transport_unavailable", "backend_transport_timeout"]);

async function waitForRecordedService(descriptor, root, { started, runs, executable, environment }) {
  const restarted = await untilServiceReady(started, async (remainingMs) => {
    const current = readDescriptor(root);
    if (current?.generation !== descriptor.generation) return null;
    // A slow owner that accepted a request gets the time that is left for it.
    if (!(await pingObservation(current, environment, runs ? remainingMs() : process.platform === "win32" ? Math.min(remainingMs(), SERVICE_ANSWER_MS) : undefined))) return null;
    try {
      return await joinCompatibleService(current, root, environment, { deadlineMs: remainingMs() });
    } catch (error) {
      if (NO_ANSWER_YET.has(error?.code)) return null;
      // A restarted service binds the generation's socket before it publishes
      // its descriptor, so a join may have checked the stopped one's.
      if (isDeepStrictEqual(readDescriptor(root), current)) throw error;
      return null;
    }
  });
  if (!restarted) {
    const ownerRunning = readDescriptor(root)?.generation === descriptor.generation &&
      (await probeGenerationState({ executable, root, generation: descriptor.generation, environment })) === "running";
    fail("recovering", {
      ownerRunning,
      startFailure: startFailure(started, descriptor, readDescriptor(root)),
    });
  }
  return restarted;
}

// An owner that does not answer restarts from the installation it records, at
// its generation, whichever bundle this CLI comes from: many releases share a
// build, so this CLI's own may be older than the owner's (#1724). An owner
// whose process holds its generation's lock is only slow: a busy computer's
// backend refuses connections while its queue is full (#3957). It is joined
// once it answers, never replaced, and nothing is started beside it. Only a
// lock state proven stopped authorizes starting a new process; an indeterminate
// probe fails as recovering instead of spawning another detached backend.
// `answered`: it did just now, so it runs.
async function recoverRecordedService(descriptor, root, options) {
  const { answered, claudeRuntime, controlPlaneIdentity, environment } = options;
  const recorded = observeRecordedInstallation(descriptor, environment);
  const executable = controlPlaneIdentity.executablePath;
  const initialState = answered
    ? "running"
    : await probeGenerationState({
      executable,
      root,
      generation: descriptor.generation,
      environment,
    });
  if (initialState !== "running" && initialState !== "stopped") {
    fail("recovering");
  }
  const runs = initialState === "running";
  const started = runs ? ALREADY_RUNNING : startService({
    activationSourceGeneration: descriptor.activationSourceGeneration,
    claudeRuntime: claudeRuntimeForControlPlane({
      controlPlaneIdentity: recorded.controlPlaneIdentity,
      currentControlPlaneIdentity: controlPlaneIdentity,
      currentRuntime: claudeRuntime,
      root,
    }),
    controlPlaneIdentity: recorded.controlPlaneIdentity,
    environment,
    generation: descriptor.generation,
    hmuxIdentity: recorded.hmuxIdentity,
    launchReason: "restart_unreachable",
    root,
  });
  return waitForRecordedService(descriptor, root, { started, runs, executable, environment });
}

// Puts the staged service of `intent` in its source's place.
async function activateStagedService(
  root,
  sourceDescriptor,
  targetDescriptor,
  intent,
  environment,
) {
  if (!isDeepStrictEqual(readDescriptor(root), sourceDescriptor)) {
    fail("local_backend_descriptor_changed");
  }
  const persisted = replacementIntentForDescriptor({
    root,
    sourceGeneration: intent.source.generation,
    targetDescriptor,
    targetBuildId: intent.target.buildId,
    targetControlPlaneIdentity: intent.target.controlPlaneIdentity,
    targetHmuxIdentity: intent.target.hmuxIdentity,
  });
  if (!isDeepStrictEqual(persisted, intent)) {
    fail("recovering");
  }
  const readiness = await pingObservation(targetDescriptor, environment);
  if (
    !readiness ||
    !currentService(
      targetDescriptor,
      readiness,
      intent.target.controlPlaneIdentity,
      intent.target.hmuxIdentity,
      intent.target.buildId,
    )
  ) {
    fail("recovering");
  }
  // The new service asks a source that answers to stop, once it is in its
  // place; one that does not answer must already be gone (activateStagedTarget).
  const requireSourceStopped = !(await pingObservation(sourceDescriptor, environment));
  const candidate = readCandidateDescriptor(root, targetDescriptor.generation);
  if (!isDeepStrictEqual(candidate, targetDescriptor)) {
    fail("recovering");
  }
  if (!isDeepStrictEqual(readDescriptor(root), sourceDescriptor)) {
    fail("local_backend_descriptor_changed");
  }
  activateStagedTarget({
    executable: validateControlPlaneIdentity(intent.target.controlPlaneIdentity, environment).executablePath,
    root,
    intent,
    requireSourceStopped,
    environment,
  });
  validateControlPlaneIdentity(intent.target.controlPlaneIdentity, environment);
  const activated = readDescriptor(root);
  if (!isDeepStrictEqual(activated, targetDescriptor)) {
    fail("local_backend_descriptor_changed");
  }
  return activated;
}

// Re-read the on-disk descriptor and require it to still equal the one this
// replacement decision was based on before recording a replacement intent;
// a concurrent descriptor change fails instead of replacing the wrong service.
function guardedReplacementIntent({
  root,
  existingDescriptor,
  environment,
  controlPlaneIdentity,
  hmuxIdentity,
  allowDowngrade,
}) {
  const observedDescriptor = readDescriptor(root);
  if (
    !observedDescriptor ||
    JSON.stringify(observedDescriptor) !== JSON.stringify(existingDescriptor)
  ) {
    fail("local_backend_descriptor_changed");
  }
  return ensureLocalBackendReplacementIntent({
    root,
    sourceDescriptor: existingDescriptor,
    sourceGeneration: existingDescriptor.generation,
    targetBuildId: CONTROL_PLANE_BUILD_ID,
    targetControlPlaneIdentity: controlPlaneIdentity,
    targetHmuxIdentity: hmuxIdentity,
    allowDowngrade,
    environment,
  });
}

function observeRecordedControlPlane(descriptor, environment) {
  return controlPlaneIdentityAt(descriptor.controlPlaneIdentity.executablePath, environment);
}

// The installation a descriptor records, as its files are now. Until it
// answers, the service may be one a reboot stopped, which restarts from the
// same installation although a remount gave its files other device numbers.
function observeRecordedInstallation(descriptor, environment) {
  const controlPlaneIdentity = observeRecordedControlPlane(descriptor, environment);
  const hmuxIdentity = resolveHmuxToolchainIdentity({
    ...environment,
    DURE_HMUX_BIN: descriptor.hmuxExecutablePath,
    DURE_HMUX_RUNTIME_BIN: descriptor.hmuxRuntimeExecutablePath,
    HMUX_DISCOVERY_ROOT:
      environmentValue(environment, "HMUX_DISCOVERY_ROOT") ?? defaultHmuxDiscoveryRoot(environment),
  });
  validateRecordedInstallation(descriptor, controlPlaneIdentity, hmuxIdentity, {
    running: false,
  });
  return { controlPlaneIdentity, hmuxIdentity };
}

// The profile of a compatible owner, which may serve only part of what this
// client knows (servedProfile); `required` is what the join needs of it, and
// `deadlineMs` how long it has to answer, the profile's own when not given.
// Connection does not activate the caller's payload; an owner that refuses the
// ping while busy answered, so it is asked again. Explicit updates and
// unavailable-service recovery retain the exact lifecycle contract below.
async function joinCompatibleService(descriptor, root, environment, { required = [], deadlineMs } = {}) {
  if (parseLocalExecutableIdentity(descriptor.controlPlaneIdentity) === null) {
    fail("cli_update_required");
  }
  const { hmuxIdentity } = observeRecordedInstallation(descriptor, environment);
  const response = await requestPastAdmission(() => performBackendProfileRequest(
    profileForDescriptor(descriptor, required), { body: { schemaVersion: 1 }, operation: "backend.ping" }, { deadlineMs, environment }));
  if (response.result?.schemaVersion !== 1 || response.result.status !== "ready") {
    fail("local_backend_unavailable");
  }
  const controlPlaneIdentity = observeRecordedControlPlane(descriptor, environment);
  validateRecordedInstallation(descriptor, controlPlaneIdentity, hmuxIdentity, {
    running: true,
  });
  if (!isDeepStrictEqual(readDescriptor(root), descriptor)) {
    fail("local_backend_descriptor_changed");
  }
  return servedProfile(descriptor, response.backend);
}

// A newer service that no longer serves this client's protocol or capabilities
// has outgrown this CLI, which must not replace it either.
const OUTGROWN_HANDSHAKES = new Set([
  "backend_transport_capability_missing",
  "backend_transport_protocol_incompatible",
]);

async function joinNewerService(descriptor, root, { cliScriptPath, environment }) {
  try {
    return await joinCompatibleService(descriptor, root, environment, { required: LOCAL_CAPABILITIES });
  } catch (error) {
    if (!(error instanceof BackendTransportError) || !OUTGROWN_HANDSHAKES.has(error.code)) throw error;
    fail("cli_older_than_backend", {
      cause: error, currentCli: currentChannelLauncher(cliScriptPath, environment)?.path,
    });
  }
}

/** The profile of the local service, joined, started or put in place. */
async function ensureService(options) {
  const root = ensureHome(options.environment);
  const existingDescriptor = readDescriptor(root);
  if (
    existingDescriptor &&
    controlPlaneBuildSequence(existingDescriptor.buildId) >
      controlPlaneBuildSequence(CONTROL_PLANE_BUILD_ID)
  ) {
    return joinNewerService(existingDescriptor, root, options);
  }
  const reuseCompatible =
    existingDescriptor?.buildId === CONTROL_PLANE_BUILD_ID &&
    existingDescriptor.schemaVersion >= EXECUTABLE_IDENTITY_DESCRIPTOR_SCHEMA_VERSION &&
    !options.activation &&
    !(await waitsForACli(existingDescriptor, root, options.environment));
  if (reuseCompatible) {
    try {
      return await joinCompatibleService(existingDescriptor, root, options.environment);
    } catch (error) {
      // Only an unavailable endpoint proceeds to the existing recovery owner.
      // Identity, capability, protocol and timeout failures are not stop authority.
      if (
        !(error instanceof BackendTransportError) ||
        error.code !== "backend_transport_unavailable"
      ) {
        throw error;
      }
      // One that stopped because another took its place is not restarted.
      if (!isDeepStrictEqual(readDescriptor(root), existingDescriptor)) {
        fail("local_backend_descriptor_changed");
      }
      // If the compatible owner still holds its generation lock (or its lock
      // state cannot be proven stopped), wait or refuse without hashing the
      // bundle or spawning identity/preflight subprocesses.
      const executable = resolveLocalBackendExecutable(
        options.cliScriptPath,
        options.environment,
      );
      const state = await probeGenerationState({
        executable,
        root,
        generation: existingDescriptor.generation,
        environment: options.environment,
      });
      if (state === "running") {
        return waitForRecordedService(existingDescriptor, root, {
          started: ALREADY_RUNNING,
          runs: true,
          executable,
          environment: options.environment,
        });
      }
      if (state === null) {
        fail("recovering");
      }
    }
  }
  const claudeRuntime = bundledClaudeRuntime(root, options.cliScriptPath);
  const controlPlaneIdentity = resolveControlPlaneIdentity(
    options.cliScriptPath,
    options.environment,
  );
  validateControlPlaneContract(controlPlaneIdentity, options.environment);
  const hmuxIdentity = resolveHmuxToolchainIdentity(options.environment, options.cliScriptPath);
  await validateControlPlanePreflight({
    claudeRuntime,
    controlPlaneIdentity,
    environment: options.environment,
    hmuxIdentity,
    root,
  });
  if (existingDescriptor) {
    const observation = await pingObservation(existingDescriptor, options.environment);
    // An owner of this build that does not answer restarts where it is
    // installed; only an activation puts another installation in its place,
    // and only once that owner's process is gone (activateStagedService).
    if (
      reuseCompatible ||
      (!observation &&
        currentServiceAuthority(
          existingDescriptor,
          { capabilities: LOCAL_CAPABILITIES },
          controlPlaneIdentity,
          hmuxIdentity,
          { running: false },
        ))
    ) {
      return recoverRecordedService(existingDescriptor, root, {
        answered: Boolean(observation), claudeRuntime, controlPlaneIdentity, environment: options.environment,
      });
    }
    // Activation selects the complete immutable installation. Its sibling CLI
    // launches connectors, so an identical binary in another bundle is not the
    // requested owner. Ordinary compatible connections returned above. On a Mac
    // an open app also replaces the owner that an app now gone has started.
    if (
      observation &&
      currentServiceAuthority(existingDescriptor, observation, controlPlaneIdentity, hmuxIdentity) &&
      !appThatStartedItIsGone(root, existingDescriptor.processId, options.environment)
    ) {
      return profileForDescriptor(existingDescriptor);
    }
    const replacementIntent = guardedReplacementIntent({
      root,
      existingDescriptor,
      environment: options.environment,
      controlPlaneIdentity,
      hmuxIdentity,
      allowDowngrade: options.activation?.allowDowngrade,
    });
    const started = startService({
      ...options,
      activationSourceGeneration: existingDescriptor.generation,
      controlPlaneIdentity: replacementIntent.target.controlPlaneIdentity,
      claudeRuntime,
      generation: replacementIntent.target.generation,
      hmuxIdentity: replacementIntent.target.hmuxIdentity,
      launchReason: "replacement",
      root,
      staged: true,
    });
    const staged = await waitForCurrentService(
      started, options.environment,
      () => readCandidateDescriptor(root, replacementIntent.target.generation),
      replacementIntent.target.generation,
      replacementIntent.target.controlPlaneIdentity,
      replacementIntent.target.hmuxIdentity,
    );
    if (!staged) fail("recovering", { startFailure: startFailure(started, existingDescriptor, readDescriptor(root)) });
    const activated = await activateStagedService(
      root, existingDescriptor, staged, replacementIntent, options.environment);
    const profile = profileForDescriptor(activated);
    options.onSwitch?.(profile);
    await untilTakenOver(activated, options.environment);
    return profile;
  }
  const started = startService({
    ...options,
    claudeRuntime,
    controlPlaneIdentity,
    hmuxIdentity,
    launchReason: "first_start",
    root,
  });
  const descriptor = await waitForCurrentService(
    started, options.environment,
    () => readDescriptor(root),
    undefined,
    controlPlaneIdentity,
    hmuxIdentity,
  );
  if (descriptor) return profileForDescriptor(descriptor);
  fail("recovering", { startFailure: startFailure(started, existingDescriptor, readDescriptor(root)) });
}

function isCanonicalManagedLocalProfile(profile, environment = process.env) {
  if (!profile || profile.id !== LOCAL_PROFILE_ID) return false;
  const root = appHome(environment);
  return (
    profile.transport?.kind === "local" &&
    managedLocalSocketPath(
      root,
      profile.transport.endpoint,
      profile.expected?.generation,
    ) &&
    profile.auth?.kind === "peer" &&
    profile.trust?.kind === "local_peer" &&
    profile.expected?.backendId === LOCAL_BACKEND_ID &&
    /^local-v1-[a-f0-9]{32}$/.test(profile.expected.generation) &&
    profile.expected.protocol?.minimum?.major === 1 &&
    profile.expected.protocol.minimum.minor === 0 &&
    profile.expected.protocol?.maximum?.major === 1 &&
    profile.expected.protocol.maximum.minor === 0
  );
}

/** The managed local backend's profile as its catalog records it, or null.
 * It neither starts nor reconciles the service, so a read that must not start
 * one can use it; a profile the running service has replaced fails its own
 * request instead. */
export function recordedManagedLocalProfile(environment = process.env) {
  let catalog;
  try {
    catalog = loadBackendProfiles({ environment });
  } catch {
    return null;
  }
  return catalog.profiles.find((profile) =>
    isCanonicalManagedLocalProfile(profile, environment)) ?? null;
}

/** This machine's backend profiles, the managed local one as its service is
 * now. */
export function loadBackendProfilesWithDefault(options) {
  return readPastSwitch(readBackendProfilesWithDefault, options);
}

async function readBackendProfilesWithDefault({
  cliScriptPath,
  environment = process.env,
  bootstrapMissing = false,
  activation = null,
}) {
  let catalog;
  try {
    catalog = loadBackendProfiles({ environment });
  } catch (error) {
    if (
      !bootstrapMissing ||
      !(error instanceof BackendProfileError) ||
      error.code !== "backend_profiles_config_missing"
    ) {
      throw error;
    }
  }
  if (catalog) {
    const managedLocal = catalog.profiles.find((profile) =>
      isCanonicalManagedLocalProfile(profile, environment),
    );
    if (!managedLocal) return catalog;
    const catalogPath = join(appHome(environment), BACKEND_PROFILES_FILE);
    let recorded = catalog;
    // Also while the new service still waits for the one it replaced: what only
    // reads, as `dure backend status` does, then asks the one that says so.
    const record = (currentProfile) => {
      recorded = recordCanonicalLocalProfile({
        expectedPrevious: managedLocal,
        currentProfile,
        isCanonical: (profile) => isCanonicalManagedLocalProfile(profile, environment),
        parseCatalog: parseBackendProfiles,
        readCatalogSource: () => readOwnerFile(catalogPath, MAX_BACKEND_PROFILES_READ_BYTES),
        replaceCatalogSource: (next, source) => replaceOwnerStateFile(catalogPath, next, source),
        fail,
      });
    };
    record(await ensureService({ cliScriptPath, environment, activation, onSwitch: record }));
    return recorded;
  }
  const root = ensureHome(environment);
  writeMissingCatalog(root, await ensureService({ cliScriptPath, environment, activation }));
  return loadBackendProfiles({ environment });
}

/** The profile a request goes to, and whether it is the managed local one.
 * With `takesChanges`, only once that one takes changes: it answers before that
 * while an older backend it replaced still runs. */
export async function selectBackendProfileForRequest({ takesChanges = false, ...options } = {}) {
  const selection = await readPastSwitch(selectProfile, options);
  if (takesChanges && selection.managedLocal) {
    const home = appHome(options.environment);
    await untilTakenOver(readDescriptor(process.platform === "win32" ? realPath(home) : home), options.environment);
  }
  return selection;
}

async function selectProfile({
  cliScriptPath,
  environment = process.env,
  explicitId,
  activation = null,
}) {
  const selected = environmentValue(environment, "DURE_BACKEND_PROFILE");
  const requestedId = explicitId ?? selected?.trim();
  if (requestedId || activation) {
    let existingCatalog;
    try {
      existingCatalog = loadBackendProfiles({ environment });
    } catch (error) {
      if (
        requestedId || !(error instanceof BackendProfileError) ||
        error.code !== "backend_profiles_config_missing"
      ) {
        throw error;
      }
    }
    if (existingCatalog) {
      const selection = selectBackendProfile(existingCatalog, { explicitId, environment });
      if (!isCanonicalManagedLocalProfile(selection.profile, environment)) {
        if (activation) fail("local_backend_activation_not_managed");
        return { ...selection, managedLocal: false };
      }
    }
  }
  const catalog = await readBackendProfilesWithDefault({
    bootstrapMissing: explicitId === undefined && !selected,
    cliScriptPath,
    environment,
    activation,
  });
  const selection = selectBackendProfile(catalog, { explicitId, environment });
  const managedLocal = isCanonicalManagedLocalProfile(selection.profile, environment);
  if (activation && !managedLocal) fail("local_backend_activation_not_managed");
  // Loading the managed catalog already reconciles its exact generation.
  // A second ensure would repeat executable hashing and could replace the
  // backend again without updating the selection returned to this caller.
  return { ...selection, managedLocal };
}
