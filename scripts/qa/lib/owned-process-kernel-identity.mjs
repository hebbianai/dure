import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import {
  macosProcessBoundaryCompileArguments,
  processMemberSnapshots,
  signalProcessGenerationSync,
} from "../../lib/process-identity.mjs";
import { macosProcessMarkerToolPath } from "./macos-ownership-observer.mjs";
import {
  isProcessStartMarkerV1,
  parsePersistedKernelStartMarkerV1,
  persistedOwnedProcessV1,
} from "./owned-process-persistence-v1.mjs";
import { qaEnvironmentValue } from "./qa-environment.mjs";
import {
  classifyOwnedGeneration,
  isDepartedProcessMember,
} from "./owned-process-generation.mjs";

export const OWNED_PROCESS_GROUP_SCRIPT = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "owned-process-group.mjs",
);

export const SCHEMA_VERSION = 1;

export const POLL_INTERVAL_MS = 20;

export const DEFAULT_TERM_GRACE_MS = 2_000;

export const DEFAULT_KILL_GRACE_MS = 1_000;

const DEFAULT_LEDGER_PRODUCER_EXIT_GRACE_MS = 30_000;

export const CLEANUP_FAILURE_EXIT_CODE = 97;

export const MAX_GRACE_MS = 10_000;

const MAX_COMMAND_TIMEOUT_MS = 2_147_483_647;

const MAX_LEDGER_PRODUCER_EXIT_GRACE_MS = 60_000;

export const OWNED_PROCESS_GROUP_ERROR = "owned_process_group_error";

export const OWNED_PROCESS_EXIT_RECEIPT_SCHEMA = "dure-qa-owned-process-exit/v1";

export const HARD_PROCESS_CONTAINMENT_CAPABILITY = "hard_process_containment_v2";

export const OWNED_PROCESS_GENERATION_LIMIT = 32_768;

export const MAX_OWNERSHIP_LEDGER_DELTA_ENTRIES =
  OWNED_PROCESS_GENERATION_LIMIT * 2 + 1;

export const MAX_FREEZE_PASSES = 32;

export const PROCESS_IDENTITY_WAIT_MS = 1_000;

export const LIVENESS_WITNESS_FD = 3;

export const LIVENESS_WITNESS_WAIT_MS = 250;

export const LIVENESS_WITNESS_VERSION = "inherited-fd-v1";

export const STARTUP_HANDSHAKE_WAIT_MS = 30_000;

export const STARTUP_HANDSHAKE_SCHEMA = "owned-process-startup-v1";

export const OWNERSHIP_LEDGER_SUFFIX = ".ownership-ledger.json";

export const OWNERSHIP_LEDGER_DELTA_SUFFIX = ".ownership-ledger-deltas-v1";

export const OWNERSHIP_LEDGER_DELTA_SCHEMA = "dure-owned-process-ledger-delta/v1";

export const OWNERSHIP_IDENTITY_DELTA_SCHEMA =
  "dure-owned-process-identity-delta/v1";

export const MAX_OWNERSHIP_LEDGER_DELTA_BYTES = 4_096;

const CLEANUP_HANDOFF_SNAPSHOT_SUFFIX = ".cleanup-handoff-frozen-v1.json";

const FROZEN_TERMINATION_REQUEST_SUFFIX = ".termination-frozen-v1.json";

export const LINUX_PROCESS_BOUNDARY = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "../../native/linux-process-boundary.py",
);

export const HARD_CONTAINMENT_KINDS = new Map([
  ["linux", "linux-pidfd-subreaper-v1"],
]);

export class OwnedProcessCleanupHandoffError extends Error {
  constructor(cause) {
    super(
      `${OWNED_PROCESS_GROUP_ERROR}: exact successor completed cleanup after supervisor uncertainty: ${boundedDiagnostic(
        cause instanceof Error ? cause.message : cause,
      )}`,
      { cause },
    );
    this.name = "OwnedProcessCleanupHandoffError";
    this.kind = "owned-process-cleanup-handoff";
  }
}

export function positiveInteger(value, name) {
  const parsed = Number(value);
  if (!Number.isSafeInteger(parsed) || parsed <= 1) {
    throw new Error(`${OWNED_PROCESS_GROUP_ERROR}: invalid ${name}`);
  }
  return parsed;
}

export function boundedMilliseconds(value, fallback, name) {
  if (value === undefined || value === "") return fallback;
  const parsed = Number(value);
  if (
    !Number.isSafeInteger(parsed) ||
    parsed < 0 ||
    parsed > MAX_GRACE_MS
  ) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: ${name} must be between 0 and ${MAX_GRACE_MS}`,
    );
  }
  return parsed;
}

export function commandTimeoutMilliseconds(value) {
  if (value === undefined) return undefined;
  if (
    !Number.isSafeInteger(value) ||
    value <= 0 ||
    value > MAX_COMMAND_TIMEOUT_MS
  ) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: command timeout must be a positive duration`,
    );
  }
  return value;
}

export function gracePeriods(environment = process.env) {
  return {
    killGraceMs: boundedMilliseconds(
      qaEnvironmentValue(environment, "PROCESS_KILL_GRACE_MS"),
      DEFAULT_KILL_GRACE_MS,
      "DURE_QA_PROCESS_KILL_GRACE_MS",
    ),
    termGraceMs: boundedMilliseconds(
      qaEnvironmentValue(environment, "PROCESS_TERM_GRACE_MS"),
      DEFAULT_TERM_GRACE_MS,
      "DURE_QA_PROCESS_TERM_GRACE_MS",
    ),
  };
}

export function ledgerProducerExitGraceMs(environment = process.env) {
  const name = "DURE_QA_PROCESS_LEDGER_PRODUCER_EXIT_GRACE_MS";
  const value = qaEnvironmentValue(
    environment,
    "PROCESS_LEDGER_PRODUCER_EXIT_GRACE_MS",
  );
  if (value === undefined || value === "") {
    return DEFAULT_LEDGER_PRODUCER_EXIT_GRACE_MS;
  }
  const parsed = Number(value);
  if (
    !Number.isSafeInteger(parsed) ||
    parsed < 0 ||
    parsed > MAX_LEDGER_PRODUCER_EXIT_GRACE_MS
  ) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: ${name} must be between 0 and ${MAX_LEDGER_PRODUCER_EXIT_GRACE_MS}`,
    );
  }
  return parsed;
}

export function processStartMarker(value, name = "process start marker") {
  if (!isProcessStartMarkerV1(value)) {
    throw new Error(`${OWNED_PROCESS_GROUP_ERROR}: invalid ${name}`);
  }
  return value;
}

export function parsedKernelStartMarker(
  value,
  name = "kernel process start marker",
) {
  const parsed = parsePersistedKernelStartMarkerV1(value);
  if (!parsed) {
    throw new Error(`${OWNED_PROCESS_GROUP_ERROR}: invalid ${name}`);
  }
  return parsed;
}

export function kernelStartMarker(value, name) {
  return parsedKernelStartMarker(value, name).marker;
}

export function exactKernelStartMarker(value, name, purpose) {
  const parsed = parsedKernelStartMarker(value, name);
  if (parsed.kind !== "exact") {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: legacy Linux process generation cannot authorize ${purpose}`,
    );
  }
  return parsed.marker;
}

function exactKernelProcessIdentity(
  value,
  purpose = "destructive authority",
) {
  const parsed = parsedKernelStartMarker(value);
  if (parsed.kind !== "exact") {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: legacy Linux process generation cannot authorize ${purpose}`,
    );
  }
  return parsed.processIdentity;
}

export function exactOwnedProcessIdentity(expected) {
  return Object.freeze({
    pid: positiveInteger(expected?.pid, "owned process identity pid"),
    processIdentity: exactKernelProcessIdentity(
      expected?.kernelStartMarker,
      "an owned process identity",
    ),
  });
}

export function classifiedOwnedGeneration(generation, member, purpose) {
  const state = classifyOwnedGeneration(generation, member);
  if (state.kind === "legacy_live") {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: legacy Linux process generation cannot authorize ${purpose}`,
    );
  }
  return state;
}

export function classifyOwnedProcess(expected, members, purpose) {
  return classifiedOwnedGeneration(
    parsedKernelStartMarker(expected.kernelStartMarker, "owned process kernel start marker"),
    members.find(({ pid }) => pid === expected.pid),
    purpose,
  );
}

export function samePersistedGeneration(left, right) {
  return left?.pid === right?.pid &&
    left?.kernelStartMarker === right?.kernelStartMarker;
}

export function sameOwnedMetadata(left, right) {
  return samePersistedGeneration(left, right) &&
    left.parentPid === right.parentPid &&
    left.groupId === right.groupId &&
    left.sessionId === right.sessionId;
}

export function ownedProcessFromMember(member, previous) {
  return persistedOwnedProcessV1(member, previous?.startMarker);
}

export function observationTimeout(deadline) {
  const timeoutMs = Math.ceil(deadline - performance.now());
  if (timeoutMs <= 0) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: process topology observation timed out`,
    );
  }
  return { timeoutMs };
}

export function canonicalPids(pids) {
  return [...new Set(pids)].sort((left, right) => left - right);
}

function samePids(actual, expected) {
  return (
    Array.isArray(actual) &&
    actual.length === expected.length &&
    expected.every((pid, index) => actual[index] === pid)
  );
}

export function observationMembers(observation, expectedScope, label) {
  const scope = observation?.scope;
  const scopeMatches =
    scope?.kind === expectedScope.kind &&
    (expectedScope.kind !== "point" ||
      samePids(scope.requestedPids, expectedScope.requestedPids)) &&
    (expectedScope.kind !== "group_census" ||
      scope.groupId === expectedScope.groupId) &&
    (expectedScope.kind !== "user_census" ||
      (scope.effectiveUid === process.geteuid?.() &&
        scope.evidence === "closed_enumeration" &&
        scope.expectedProcess?.pid === expectedScope.expectedProcess?.pid &&
        scope.expectedProcess?.processIdentity ===
          expectedScope.expectedProcess?.processIdentity));
  if (observation?.status !== "complete" || !scopeMatches) {
    const diagnostic = observation?.diagnostic
      ? ` (${boundedDiagnostic(observation.diagnostic)})`
      : "";
    if (
      scopeMatches && expectedScope.expectedProcess &&
      observation?.reason === "process_generation_changed"
    ) {
      throw new Error(
        `${OWNED_PROCESS_GROUP_ERROR}: process group leader generation changed${diagnostic}`,
      );
    }
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: ${label} is incomplete: ${boundedDiagnostic(
        observation?.reason,
      )}${diagnostic}`,
    );
  }
  return observation.members;
}

export async function observeProcessClosureCandidates(
  descriptor,
  historical,
  observeMembers,
  deadline,
) {
  const { groupId, leaderPid, leaderKernelStartMarker } = descriptor;
  const persisted = [...historical];
  const generation = parsedKernelStartMarker(leaderKernelStartMarker);
  const userScope = {
    kind: "user_census",
    ...(generation.kind === "exact"
      ? {
          expectedProcess: {
            pid: leaderPid,
            processIdentity: generation.processIdentity,
          },
        }
      : {}),
  };
  const user = observationMembers(
    await observeMembers(
      userScope,
      observationTimeout(deadline),
    ),
    userScope,
    "current-user process census",
  );
  const groupScope = { groupId, kind: "group_census" };
  const group = observationMembers(
    await observeMembers(
      { groupId, kind: "group_census" },
      observationTimeout(deadline),
    ),
    groupScope,
    "owned process-group census",
  );
  const historicalPids = canonicalPids(persisted.map(({ pid }) => pid));
  const pointScope = { kind: "point", requestedPids: historicalPids };
  const points = observationMembers(
    await observeMembers(
      { kind: "point", pids: historicalPids },
      observationTimeout(deadline),
    ),
    pointScope,
    "historical process observation",
  );
  const current = new Map(user.map((member) => [member.pid, member]));
  for (const [pid, member] of current) {
    if (member.groupId === groupId) current.delete(pid);
  }
  for (const member of group) current.set(member.pid, member);
  for (const pid of historicalPids) current.delete(pid);
  for (const member of points) current.set(member.pid, member);
  return [...current.values()];
}

export function cleanupHandoffSnapshotPath(descriptorPath) {
  return `${path.resolve(descriptorPath)}${CLEANUP_HANDOFF_SNAPSHOT_SUFFIX}`;
}

export function frozenTerminationRequestPath(descriptorPath) {
  return `${path.resolve(descriptorPath)}${FROZEN_TERMINATION_REQUEST_SUFFIX}`;
}

export function macosProcessMarkerCompileArguments(executable) {
  return macosProcessBoundaryCompileArguments(executable);
}

function prepareMacosProcessMarkerTool(descriptorPath) {
  const executable = macosProcessMarkerToolPath(descriptorPath);
  if (fs.existsSync(executable)) return executable;
  const temporary = `${executable}.${process.pid}.tmp`;
  const result = spawnSync(
    "cc",
    macosProcessMarkerCompileArguments(temporary),
    {
      encoding: "utf8",
      maxBuffer: 1024 * 1024,
    },
  );
  if (result.status !== 0) {
    fs.rmSync(temporary, { force: true });
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: could not prepare exact process marker helper`,
    );
  }
  try {
    fs.renameSync(temporary, executable);
    fs.chmodSync(executable, 0o700);
  } finally {
    fs.rmSync(temporary, { force: true });
  }
  return executable;
}

export function boundedDiagnostic(value, fallback = "none") {
  const rendered = String(value ?? "").trim().replaceAll(/\s+/gu, " ");
  return (rendered || fallback).slice(0, 256);
}

function exactKernelObservation(pid) {
  const observation = processMemberSnapshots([pid]);
  if (observation.status !== "complete") {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: exact process generation observation is incomplete`,
    );
  }
  return observation.members[0];
}

function exactGenerationState(expected) {
  const member = exactKernelObservation(expected.pid);
  const state = classifyOwnedProcess(
    expected,
    member ? [member] : [],
    "cleanup state",
  );
  // The controller vocabulary is a projection, not another generation check.
  if (state.kind !== "current") return "gone";
  return state.member.state === "stopped"
    ? "quiescent"
    : "running";
}

function signalExactKernelGeneration(expected, signal) {
  const expectedIdentity = exactKernelProcessIdentity(
    expected.kernelStartMarker,
    "a signal",
  );
  // The native signal boundary atomically compares this generation itself.
  return signalProcessGenerationSync(
    { pid: expected.pid, processIdentity: expectedIdentity },
    signal,
  );
}

export function exactProcessControllerForDescriptor(descriptorPath) {
  if (process.platform === "darwin") {
    prepareMacosProcessMarkerTool(descriptorPath);
  } else if (process.platform !== "linux") {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: exact process generation is unsupported`,
    );
  }
  return {
    generationState: exactGenerationState,
    signalGeneration: signalExactKernelGeneration,
  };
}

export function processMetadataId(value, name) {
  const parsed = Number(value);
  if (!Number.isSafeInteger(parsed) || parsed < 0) {
    throw new Error(`${OWNED_PROCESS_GROUP_ERROR}: invalid ${name}`);
  }
  return parsed;
}

export function observeExactProcessGeneration(
  pid = process.pid,
) {
  pid = positiveInteger(pid, "process identity pid");
  const member = exactKernelObservation(pid);
  return !isDepartedProcessMember(member)
    ? persistedOwnedProcessV1(member)
    : undefined;
}

export async function waitForProcessIdentity(pid, timeoutMs = PROCESS_IDENTITY_WAIT_MS) {
  // Require several completed point observations before declaring startup
  // identity unavailable so a single loaded adapter invocation cannot consume
  // the whole discovery window.
  const MIN_IDENTITY_OBSERVATIONS = 3;
  const deadline = Date.now() + timeoutMs;
  let observations = 0;
  do {
    const member = exactKernelObservation(pid);
    if (!isDepartedProcessMember(member)) {
      return persistedOwnedProcessV1(member);
    }
    observations += 1;
    await sleep(POLL_INTERVAL_MS);
  } while (Date.now() < deadline || observations < MIN_IDENTITY_OBSERVATIONS);
  throw new Error(
    `${OWNED_PROCESS_GROUP_ERROR}: process ${pid} has no observable generation`,
  );
}

function currentProcessGroupId() {
  const member = exactKernelObservation(process.pid);
  if (!member || member.state === "zombie") {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: could not resolve caller process group`,
    );
  }
  return positiveInteger(member.groupId, "caller process group");
}

export function assertSafeGroup(groupId) {
  if (groupId === currentProcessGroupId()) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: refusing to signal the caller process group`,
    );
  }
}

export function sleep(milliseconds) {
  return new Promise((resolve) => setTimeout(resolve, milliseconds));
}

export function signalExactProcess(
  expected,
  signal,
  { member, signalGeneration } = {},
) {
  const pid = positiveInteger(expected?.pid, "signal process pid");
  processStartMarker(expected?.startMarker, "signal process start marker");
  const expectedIdentity = exactKernelProcessIdentity(
    expected?.kernelStartMarker,
    "a signal",
  );
  if (!signalGeneration) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: exact process signal controller is required`,
    );
  }
  const observed = member === undefined
    ? exactKernelObservation(pid)
    : member;
  const state = classifyOwnedGeneration(
    { kind: "exact", processIdentity: expectedIdentity }, observed,
  );
  if (state.kind === "departed") return false;
  if (state.kind === "reused") {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: refusing to signal a reused process generation`,
    );
  }
  return signalGeneration(expected, signal);
}

export function processIsStopped(record) {
  return record.state === "stopped";
}

export function exactGenerationIsLive(expected, processController) {
  return processController.generationState(expected) !== "gone";
}

export function ownedProcessClosure(
  groupId,
  members,
  historical = [],
  { seedProcessGroup = true } = {},
) {
  const owned = new Set();
  if (seedProcessGroup) {
    for (const member of members) {
      if (member.groupId === groupId) owned.add(member.pid);
    }
  }
  for (const expected of historical) {
    const observed = classifyOwnedProcess(
      expected,
      members,
      "ownership discovery",
    ).member;
    if (observed) {
      owned.add(observed.pid);
    }
  }
  let changed = true;
  while (changed) {
    changed = false;
    for (const member of members) {
      if (!owned.has(member.pid) && owned.has(member.parentPid)) {
        owned.add(member.pid);
        changed = true;
      }
    }
  }
  return members.filter((member) =>
    owned.has(member.pid) && !isDepartedProcessMember(member)
  );
}

export function writeAtomicJson(destination, value) {
  const target = path.resolve(destination);
  const temporary = `${target}.${process.pid}.tmp`;
  fs.writeFileSync(temporary, `${JSON.stringify(value)}\n`, {
    flag: "wx",
    mode: 0o600,
  });
  try {
    fs.renameSync(temporary, target);
  } finally {
    fs.rmSync(temporary, { force: true });
  }
}

export function writeNewAtomicJson(destination, value) {
  const target = path.resolve(destination);
  const temporary = `${target}.${process.pid}.tmp`;
  fs.writeFileSync(temporary, `${JSON.stringify(value)}\n`, {
    flag: "wx",
    mode: 0o600,
  });
  try {
    fs.linkSync(temporary, target);
  } finally {
    fs.rmSync(temporary, { force: true });
  }
}

export function fileIdentity(file, label) {
  const stat = fs.lstatSync(file);
  if (!stat.isFile() || stat.isSymbolicLink()) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: ${label} is not a direct file`,
    );
  }
  return { device: String(stat.dev), inode: String(stat.ino) };
}

export function directoryIdentity(directory, label) {
  const stat = fs.lstatSync(directory);
  if (!stat.isDirectory() || stat.isSymbolicLink()) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: ${label} is not a direct directory`,
    );
  }
  return { device: String(stat.dev), inode: String(stat.ino) };
}
