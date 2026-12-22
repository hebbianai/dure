import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { macosProcessMarkerToolPath } from "./macos-ownership-observer.mjs";
import {
  HARD_CONTAINMENT_KINDS,
  LIVENESS_WITNESS_VERSION,
  OWNED_PROCESS_GROUP_ERROR,
  SCHEMA_VERSION,
  cleanupHandoffSnapshotPath,
  frozenTerminationRequestPath,
  kernelStartMarker,
  positiveInteger,
  processStartMarker,
  writeNewAtomicJson,
} from "./owned-process-kernel-identity.mjs";
import {
  ownershipLedgerPath,
  removeOwnershipLedgerDeltas,
} from "./owned-process-ledger.mjs";

function validateDescriptor(value, expectedSupervisorPid) {
  if (
    value?.schemaVersion !== SCHEMA_VERSION ||
    typeof value !== "object" ||
    value === null
  ) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: invalid process group descriptor`,
    );
  }
  const groupId = positiveInteger(value.groupId, "descriptor process group");
  const leaderPid = positiveInteger(value.leaderPid, "descriptor leader");
  const supervisorPid = positiveInteger(
    value.supervisorPid,
    "descriptor supervisor",
  );
  const leaderStartMarker =
    value.leaderStartMarker === undefined
      ? undefined
      : processStartMarker(
          value.leaderStartMarker,
          "descriptor leader start marker",
        );
  const leaderKernelStartMarker =
    value.leaderKernelStartMarker === undefined
      ? undefined
      : kernelStartMarker(
          value.leaderKernelStartMarker,
          "descriptor leader kernel start marker",
        );
  const supervisorStartMarker =
    value.supervisorStartMarker === undefined
      ? undefined
      : processStartMarker(
          value.supervisorStartMarker,
          "descriptor supervisor start marker",
        );
  const supervisorKernelStartMarker =
    value.supervisorKernelStartMarker === undefined
      ? undefined
      : kernelStartMarker(
          value.supervisorKernelStartMarker,
          "descriptor supervisor kernel start marker",
        );
  if (value.livenessWitnessVersion !== LIVENESS_WITNESS_VERSION) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: descriptor has no supported liveness witness`,
    );
  }
  const terminateDetachedOwnedGenerations =
    value.terminateDetachedOwnedGenerations === true;
  const hardContainmentKind = value.hardContainmentKind;
  if (
    hardContainmentKind !== undefined &&
    ![...HARD_CONTAINMENT_KINDS.values()].includes(hardContainmentKind)
  ) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: descriptor has an unsupported hard containment boundary`,
    );
  }
  if (groupId !== leaderPid) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: leader does not own its process group`,
    );
  }
  if (
    expectedSupervisorPid !== undefined &&
    supervisorPid !== positiveInteger(expectedSupervisorPid, "expected supervisor")
  ) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: supervisor identity does not match`,
    );
  }
  return {
    groupId,
    hardContainmentKind,
    leaderKernelStartMarker,
    leaderPid,
    leaderStartMarker,
    livenessWitnessVersion: value.livenessWitnessVersion,
    schemaVersion: SCHEMA_VERSION,
    supervisorPid,
    supervisorKernelStartMarker,
    supervisorStartMarker,
    terminateDetachedOwnedGenerations,
  };
}

export function readOwnedProcessGroup(
  descriptorPath,
  expectedSupervisorPid,
) {
  const value = JSON.parse(fs.readFileSync(descriptorPath, "utf8"));
  return {
    ...validateDescriptor(value, expectedSupervisorPid),
    descriptorPath: path.resolve(descriptorPath),
  };
}

export function writeDescriptor(descriptorPath, descriptor) {
  if (fs.existsSync(descriptorPath)) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: descriptor already exists`,
    );
  }
  writeNewAtomicJson(descriptorPath, descriptor);
}

function assertOwnedDescriptorCurrent(descriptorPath, expected) {
  if (!fs.existsSync(descriptorPath)) return undefined;
  let current;
  try {
    current = readOwnedProcessGroup(descriptorPath, expected.supervisorPid);
  } catch (error) {
    if (error?.code === "ENOENT") return undefined;
    throw error;
  }
  if (current.groupId !== expected.groupId) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: refusing to remove a replacement descriptor`,
    );
  }
  if (
    expected.leaderStartMarker &&
    current.leaderStartMarker !== expected.leaderStartMarker
  ) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: refusing to remove a replacement descriptor generation`,
    );
  }
  if (
    expected.leaderKernelStartMarker &&
    current.leaderKernelStartMarker !== expected.leaderKernelStartMarker
  ) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: refusing to remove a replacement kernel generation`,
    );
  }
  if (
    expected.supervisorStartMarker &&
    current.supervisorStartMarker !== expected.supervisorStartMarker
  ) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: refusing to remove a replacement supervisor generation`,
    );
  }
  if (
    expected.supervisorKernelStartMarker &&
    current.supervisorKernelStartMarker !==
      expected.supervisorKernelStartMarker
  ) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: refusing to remove a replacement supervisor kernel generation`,
    );
  }
  return current;
}

export function removeOwnedDescriptor(descriptorPath, expected) {
  if (!assertOwnedDescriptorCurrent(descriptorPath, expected)) return;
  removeOwnershipLedgerDeltas(descriptorPath);
  fs.rmSync(descriptorPath, { force: true });
  fs.rmSync(ownershipLedgerPath(descriptorPath), { force: true });
  fs.rmSync(macosProcessMarkerToolPath(descriptorPath), { force: true });
  fs.rmSync(cleanupHandoffSnapshotPath(descriptorPath), { force: true });
  fs.rmSync(frozenTerminationRequestPath(descriptorPath), { force: true });
}

export function signalExitCode(signal) {
  const number = os.constants.signals[signal];
  return Number.isInteger(number) ? 128 + number : 1;
}
