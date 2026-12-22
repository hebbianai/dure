import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import {
  MAX_OWNERSHIP_LEDGER_DELTA_BYTES,
  MAX_OWNERSHIP_LEDGER_DELTA_ENTRIES,
  OWNED_PROCESS_GENERATION_LIMIT,
  OWNED_PROCESS_GROUP_ERROR,
  OWNERSHIP_IDENTITY_DELTA_SCHEMA,
  OWNERSHIP_LEDGER_DELTA_SCHEMA,
  OWNERSHIP_LEDGER_DELTA_SUFFIX,
  OWNERSHIP_LEDGER_SUFFIX,
  SCHEMA_VERSION,
  directoryIdentity,
  exactKernelStartMarker,
  fileIdentity,
  frozenTerminationRequestPath,
  kernelStartMarker,
  positiveInteger,
  processMetadataId,
  processStartMarker,
  writeAtomicJson,
  writeNewAtomicJson,
} from "./owned-process-kernel-identity.mjs";

export function ownershipLedgerPath(descriptorPath) {
  return `${path.resolve(descriptorPath)}${OWNERSHIP_LEDGER_SUFFIX}`;
}

export function ledgerProcess(record) {
  return {
    groupId: processMetadataId(record?.groupId, "ledger process group"),
    kernelStartMarker: kernelStartMarker(
      record?.kernelStartMarker,
      "ledger process kernel start marker",
    ),
    parentPid: processMetadataId(record?.parentPid, "ledger process parent"),
    pid: positiveInteger(record?.pid, "ledger process pid"),
    sessionId: processMetadataId(record?.sessionId, "ledger process session"),
    startMarker: processStartMarker(
      record?.startMarker,
      "ledger process start marker",
    ),
  };
}

export function ledgerIdentityOnlyProcess(record) {
  const pid = positiveInteger(record?.pid, "ledger identity process pid");
  const parentPid = positiveInteger(
    record?.parentPid,
    "ledger identity process parent",
  );
  if (pid === parentPid) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: ledger identity process cannot parent itself`,
    );
  }
  return {
    kernelStartMarker: exactKernelStartMarker(
      record?.kernelStartMarker,
      "ledger identity process kernel start marker",
      "identity-only ownership",
    ),
    parentKernelStartMarker: exactKernelStartMarker(
      record?.parentKernelStartMarker,
      "ledger identity parent kernel start marker",
      "identity-only ownership",
    ),
    parentPid,
    pid,
  };
}

function ownershipLedger(
  descriptor,
  processes,
  healthy = true,
  failureReason,
  identityOnlyProcesses = [],
) {
  return {
    ...(failureReason === undefined ? {} : { failureReason }),
    groupId: descriptor.groupId,
    ...(descriptor.hardContainmentKind
      ? { hardContainmentKind: descriptor.hardContainmentKind }
      : {}),
    healthy,
    identityOnlyProcesses: [...identityOnlyProcesses]
      .map(ledgerIdentityOnlyProcess)
      .sort((left, right) => left.pid - right.pid),
    leaderKernelStartMarker: descriptor.leaderKernelStartMarker,
    leaderStartMarker: descriptor.leaderStartMarker,
    processes: [...processes]
      .map(ledgerProcess)
      .sort((left, right) => left.pid - right.pid),
    schemaVersion: SCHEMA_VERSION,
    livenessWitnessVersion: descriptor.livenessWitnessVersion,
    supervisorPid: descriptor.supervisorPid,
    supervisorKernelStartMarker: descriptor.supervisorKernelStartMarker,
    supervisorStartMarker: descriptor.supervisorStartMarker,
    terminateDetachedOwnedGenerations:
      descriptor.terminateDetachedOwnedGenerations === true,
  };
}

function ownershipLedgerDeltaRoot(descriptorPath) {
  return `${path.resolve(descriptorPath)}${OWNERSHIP_LEDGER_DELTA_SUFFIX}`;
}

function ownershipLedgerAuthorityDigest(descriptor) {
  return crypto
    .createHash("sha256")
    .update(
      JSON.stringify({
        groupId: descriptor.groupId,
        hardContainmentKind: descriptor.hardContainmentKind ?? null,
        leaderKernelStartMarker: descriptor.leaderKernelStartMarker,
        leaderStartMarker: descriptor.leaderStartMarker,
        livenessWitnessVersion: descriptor.livenessWitnessVersion,
        supervisorKernelStartMarker: descriptor.supervisorKernelStartMarker,
        supervisorPid: descriptor.supervisorPid,
        supervisorStartMarker: descriptor.supervisorStartMarker,
        terminateDetachedOwnedGenerations:
          descriptor.terminateDetachedOwnedGenerations === true,
      }),
    )
    .digest("hex");
}

export function removeOwnershipLedgerDeltas(descriptorPath) {
  const root = ownershipLedgerDeltaRoot(descriptorPath);
  if (!fs.existsSync(root)) return;
  directoryIdentity(root, "ownership ledger delta root");
  for (const entry of fs.readdirSync(root)) {
    const file = path.join(root, entry);
    fileIdentity(file, "ownership ledger delta");
    fs.unlinkSync(file);
  }
  fs.rmdirSync(root);
}

export function writeOwnershipLedgerDelta(descriptor, record, sequence) {
  const root = ownershipLedgerDeltaRoot(descriptor.descriptorPath);
  if (!fs.existsSync(root)) {
    fs.mkdirSync(root, { mode: 0o700 });
  } else {
    directoryIdentity(root, "ownership ledger delta root");
  }
  const file = path.join(root, `${String(sequence).padStart(8, "0")}.json`);
  if (fs.existsSync(file)) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: ownership ledger delta already exists`,
    );
  }
  writeAtomicJson(file, {
    authority: ownershipLedgerAuthorityDigest(descriptor),
    process: ledgerProcess(record),
    schema: OWNERSHIP_LEDGER_DELTA_SCHEMA,
  });
}

export function writeOwnershipIdentityDelta(descriptor, record, sequence) {
  const root = ownershipLedgerDeltaRoot(descriptor.descriptorPath);
  if (!fs.existsSync(root)) {
    fs.mkdirSync(root, { mode: 0o700 });
  } else {
    directoryIdentity(root, "ownership ledger delta root");
  }
  const file = path.join(root, `${String(sequence).padStart(8, "0")}.json`);
  if (fs.existsSync(file)) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: ownership ledger delta already exists`,
    );
  }
  writeAtomicJson(file, {
    authority: ownershipLedgerAuthorityDigest(descriptor),
    identity: ledgerIdentityOnlyProcess(record),
    schema: OWNERSHIP_IDENTITY_DELTA_SCHEMA,
  });
}

function readOwnershipLedgerDeltas(descriptor) {
  const root = ownershipLedgerDeltaRoot(descriptor.descriptorPath);
  if (!fs.existsSync(root)) {
    return { entries: [], publicationComplete: true };
  }
  directoryIdentity(root, "ownership ledger delta root");
  const rawEntries = fs.readdirSync(root);
  if (rawEntries.length > MAX_OWNERSHIP_LEDGER_DELTA_ENTRIES) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: ownership ledger delta limit exceeded`,
    );
  }
  const authority = ownershipLedgerAuthorityDigest(descriptor);
  const entries = [];
  let publicationComplete = true;
  for (const entry of rawEntries.sort()) {
    if (/^\d{8}\.json\.\d+\.tmp$/u.test(entry)) {
      publicationComplete = false;
      continue;
    }
    if (!/^\d{8}\.json$/u.test(entry)) {
      throw new Error(
        `${OWNED_PROCESS_GROUP_ERROR}: invalid ownership ledger delta name`,
      );
    }
    const file = path.join(root, entry);
    fileIdentity(file, "ownership ledger delta");
    const stat = fs.statSync(file);
    if (stat.size <= 0 || stat.size > MAX_OWNERSHIP_LEDGER_DELTA_BYTES) {
      throw new Error(
        `${OWNED_PROCESS_GROUP_ERROR}: invalid ownership ledger delta size`,
      );
    }
    const value = JSON.parse(fs.readFileSync(file, "utf8"));
    if (value?.authority !== authority) {
      throw new Error(
        `${OWNED_PROCESS_GROUP_ERROR}: invalid ownership ledger delta authority`,
      );
    }
    if (value?.schema === OWNERSHIP_LEDGER_DELTA_SCHEMA) {
      entries.push({ kind: "process", value: ledgerProcess(value.process) });
    } else if (value?.schema === OWNERSHIP_IDENTITY_DELTA_SCHEMA) {
      entries.push({
        kind: "identity",
        value: ledgerIdentityOnlyProcess(value.identity),
      });
    } else {
      throw new Error(
        `${OWNED_PROCESS_GROUP_ERROR}: invalid ownership ledger delta schema`,
      );
    }
  }
  return { entries, publicationComplete };
}

function ledgerGenerationKey(pid, kernelStartMarker) {
  return `${pid}\0${kernelStartMarker}`;
}

export function classifyIdentityOnlyProcessChains(processes, identityOnlyProcesses) {
  const fullGenerations = new Set(
    [...processes].map((record) =>
      ledgerGenerationKey(record.pid, record.kernelStartMarker)
    ),
  );
  const identityGenerations = new Map(
    [...identityOnlyProcesses].map((record) => [
      ledgerGenerationKey(record.pid, record.kernelStartMarker),
      record,
    ]),
  );
  const complete = [];
  const incomplete = [];
  for (const identity of identityGenerations.values()) {
    const visited = new Set([
      ledgerGenerationKey(identity.pid, identity.kernelStartMarker),
    ]);
    let current = identity;
    for (;;) {
      const parentKey = ledgerGenerationKey(
        current.parentPid,
        current.parentKernelStartMarker,
      );
      if (fullGenerations.has(parentKey)) {
        complete.push(identity);
        break;
      }
      const parent = identityGenerations.get(parentKey);
      if (!parent) {
        incomplete.push(identity);
        break;
      }
      if (visited.has(parentKey)) {
        throw new Error(
          `${OWNED_PROCESS_GROUP_ERROR}: identity-only ownership chain is cyclic`,
        );
      }
      visited.add(parentKey);
      current = parent;
    }
  }
  return { complete, incomplete };
}

function assertIdentityOnlyProcessChains(processes, identityOnlyProcesses) {
  const { incomplete } = classifyIdentityOnlyProcessChains(
    processes,
    identityOnlyProcesses,
  );
  if (incomplete.length > 0) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: identity-only ownership chain is incomplete`,
    );
  }
}

export function readOwnershipLedgerSnapshot(
  descriptor,
  { allowUnhealthyForCleanup = false } = {},
) {
  const file = ownershipLedgerPath(descriptor.descriptorPath);
  const value = JSON.parse(fs.readFileSync(file, "utf8"));
  const healthIsUsable =
    value?.healthy === true ||
    (allowUnhealthyForCleanup &&
      value?.healthy === false &&
      typeof value?.failureReason === "string" &&
      value.failureReason.length > 0 &&
      value.failureReason.length <= 512);
  if (
    value?.schemaVersion !== SCHEMA_VERSION ||
    !healthIsUsable ||
    value?.groupId !== descriptor.groupId ||
    value?.hardContainmentKind !== descriptor.hardContainmentKind ||
    value?.leaderKernelStartMarker !== descriptor.leaderKernelStartMarker ||
    value?.leaderStartMarker !== descriptor.leaderStartMarker ||
    value?.livenessWitnessVersion !== descriptor.livenessWitnessVersion ||
    value?.supervisorPid !== descriptor.supervisorPid ||
    value?.supervisorKernelStartMarker !==
      descriptor.supervisorKernelStartMarker ||
    value?.supervisorStartMarker !== descriptor.supervisorStartMarker ||
    (value?.terminateDetachedOwnedGenerations === true) !==
      (descriptor.terminateDetachedOwnedGenerations === true) ||
    !Array.isArray(value?.processes) ||
    value.processes.length > OWNED_PROCESS_GENERATION_LIMIT
  ) {
    const failureReason =
      typeof value?.failureReason === "string" &&
      value.failureReason.length > 0 &&
      value.failureReason.length <= 512
        ? `: ${value.failureReason}`
        : "";
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: ownership ledger is unavailable or unhealthy${failureReason}`,
    );
  }
  const processes = new Map(
    value.processes.map((record) => {
      const validated = ledgerProcess(record);
      return [validated.pid, validated];
    }),
  );
  const rawIdentityOnlyProcesses = value.identityOnlyProcesses ?? [];
  if (
    !Array.isArray(rawIdentityOnlyProcesses) ||
    rawIdentityOnlyProcesses.length > OWNED_PROCESS_GENERATION_LIMIT
  ) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: ownership ledger identity limit exceeded`,
    );
  }
  const identityOnlyProcesses = new Map(
    rawIdentityOnlyProcesses.map((record) => {
      const validated = ledgerIdentityOnlyProcess(record);
      return [validated.pid, validated];
    }),
  );
  if (
    identityOnlyProcesses.size !== rawIdentityOnlyProcesses.length ||
    [...identityOnlyProcesses.keys()].some((pid) => processes.has(pid))
  ) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: ownership ledger has conflicting generations`,
    );
  }
  const deltaView = readOwnershipLedgerDeltas(descriptor);
  for (const entry of deltaView.entries) {
    if (entry.kind === "process") {
      processes.set(entry.value.pid, entry.value);
      identityOnlyProcesses.delete(entry.value.pid);
    } else {
      identityOnlyProcesses.set(entry.value.pid, entry.value);
      processes.delete(entry.value.pid);
    }
  }
  if (
    processes.size + identityOnlyProcesses.size >
      OWNED_PROCESS_GENERATION_LIMIT
  ) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: ownership ledger limit exceeded`,
    );
  }
  return {
    identityOnlyProcesses: [...identityOnlyProcesses.values()].sort(
      (left, right) => left.pid - right.pid,
    ),
    processes: [...processes.values()].sort(
      (left, right) => left.pid - right.pid,
    ),
    publicationComplete: deltaView.publicationComplete,
  };
}

function readOwnershipLedgerView(descriptor, options) {
  const view = readOwnershipLedgerSnapshot(descriptor, options);
  assertIdentityOnlyProcessChains(
    view.processes,
    view.identityOnlyProcesses,
  );
  return view;
}

export function readOwnershipLedger(descriptor, options) {
  return readOwnershipLedgerView(descriptor, options).processes;
}

export function readOwnedProcessLedger(descriptor) {
  return readOwnershipLedger(descriptor);
}

export function readOwnedProcessLedgerForCleanup(descriptor) {
  return readOwnershipLedger(descriptor, {
    allowUnhealthyForCleanup: true,
  });
}

export function readOwnedProcessLedgerForRetirement(descriptor) {
  const view = readOwnershipLedgerView(descriptor);
  if (!view.publicationComplete) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: incomplete ownership ledger delta`,
    );
  }
  if (view.identityOnlyProcesses.length > 0) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: identity-only ownership requires exact recovery`,
    );
  }
  return view.processes;
}

export function writeOwnershipLedger(
  descriptor,
  processes,
  healthy = true,
  failureReason,
  identityOnlyProcesses = [],
) {
  writeAtomicJson(
    ownershipLedgerPath(descriptor.descriptorPath),
    ownershipLedger(
      descriptor,
      processes,
      healthy,
      failureReason,
      identityOnlyProcesses,
    ),
  );
}

export function frozenProcessSnapshot(descriptor, processes) {
  return {
    groupId: descriptor.groupId,
    ...(descriptor.hardContainmentKind
      ? { hardContainmentKind: descriptor.hardContainmentKind }
      : {}),
    leaderKernelStartMarker: descriptor.leaderKernelStartMarker,
    leaderPid: descriptor.leaderPid,
    leaderStartMarker: descriptor.leaderStartMarker,
    processes: processes
      .map(({
        groupId,
        kernelStartMarker,
        parentPid,
        pid,
        sessionId,
        startMarker,
      }) => ({
        groupId,
        kernelStartMarker,
        parentPid,
        pid,
        sessionId,
        startMarker,
      }))
      .sort((left, right) => left.pid - right.pid),
    schemaVersion: SCHEMA_VERSION,
    livenessWitnessVersion: descriptor.livenessWitnessVersion,
    supervisorPid: descriptor.supervisorPid,
    supervisorKernelStartMarker: descriptor.supervisorKernelStartMarker,
    supervisorStartMarker: descriptor.supervisorStartMarker,
    terminateDetachedOwnedGenerations:
      descriptor.terminateDetachedOwnedGenerations === true,
  };
}

export function publishFrozenTerminationRequest(descriptor, frozen) {
  const requestPath = frozenTerminationRequestPath(descriptor.descriptorPath);
  const request = frozenProcessSnapshot(descriptor, frozen.processes);
  try {
    writeNewAtomicJson(requestPath, request);
  } catch (error) {
    if (error?.code !== "EEXIST") throw error;
    const existing = readFrozenProcessTree(requestPath, descriptor);
    if (
      JSON.stringify(frozenProcessSnapshot(descriptor, existing.processes)) !==
      JSON.stringify(request)
    ) {
      throw new Error(
        `${OWNED_PROCESS_GROUP_ERROR}: conflicting frozen termination request`,
        { cause: error },
      );
    }
  }
}

export function readFrozenTerminationRequest(descriptor) {
  try {
    return readFrozenProcessTree(
      frozenTerminationRequestPath(descriptor.descriptorPath),
      descriptor,
    );
  } catch (error) {
    if (error?.code === "ENOENT") return undefined;
    throw error;
  }
}

function validateFrozenProcess(value) {
  return {
    groupId: processMetadataId(value?.groupId, "frozen process group"),
    kernelStartMarker: kernelStartMarker(
      value?.kernelStartMarker,
      "frozen process kernel start marker",
    ),
    parentPid: processMetadataId(value?.parentPid, "frozen process parent"),
    pid: positiveInteger(value?.pid, "frozen process pid"),
    sessionId: processMetadataId(value?.sessionId, "frozen process session"),
    startMarker: processStartMarker(
      value?.startMarker,
      "frozen process start marker",
    ),
  };
}

export function readFrozenProcessTree(file, descriptor) {
  const value = JSON.parse(fs.readFileSync(file, "utf8"));
  if (
    value?.schemaVersion !== SCHEMA_VERSION ||
    value?.groupId !== descriptor.groupId ||
    value?.hardContainmentKind !== descriptor.hardContainmentKind ||
    value?.leaderKernelStartMarker !== descriptor.leaderKernelStartMarker ||
    value?.leaderPid !== descriptor.leaderPid ||
    value?.leaderStartMarker !== descriptor.leaderStartMarker ||
    value?.livenessWitnessVersion !== descriptor.livenessWitnessVersion ||
    value?.supervisorPid !== descriptor.supervisorPid ||
    value?.supervisorKernelStartMarker !==
      descriptor.supervisorKernelStartMarker ||
    value?.supervisorStartMarker !== descriptor.supervisorStartMarker ||
    (value?.terminateDetachedOwnedGenerations === true) !==
      (descriptor.terminateDetachedOwnedGenerations === true) ||
    !Array.isArray(value?.processes)
  ) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: invalid frozen process tree`,
    );
  }
  if (value.processes.length > OWNED_PROCESS_GENERATION_LIMIT) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: frozen process tree exceeds generation limit ` +
        `(count=${value.processes.length}; limit=${OWNED_PROCESS_GENERATION_LIMIT})`,
    );
  }
  return {
    ...value,
    processes: value.processes.map(validateFrozenProcess),
  };
}
