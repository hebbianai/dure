import { spawn } from "node:child_process";
import { homedir } from "node:os";
import { fileURLToPath } from "node:url";
import {
  CHILD_IDENTITY_TIMEOUT_MS,
  DEFAULT_CONNECTION_TIMEOUT_MS,
  DEV_LAUNCH_CHILD_GENERATION_ENV,
  DEV_LAUNCH_FRONTEND_AUTHORITY_CAPABILITY,
  DEV_LAUNCH_FRONTEND_GENERATION_ENV,
  DEV_LAUNCH_SUPERVISOR_PROTOCOL_VERSION,
  DEV_LAUNCH_SUPERVISOR_SCHEMA_VERSION,
  FRONTEND_ACTIVATION_TIMEOUT_MS,
  PARENT_RELOAD_CAPABILITY,
  exactParentHandoff,
  parseDevLaunchChildActivationFailure,
  parseDevLaunchChildReady,
  parseDevLaunchFrontendActivation,
  parseDevLaunchFrontendReady,
  parseDevLaunchFrontendUnavailable,
  parseDevLaunchGeneration,
  randomIdentity,
  redactDevLaunchCapability,
  sameDevLaunchGeneration,
  sameDevLaunchIdentity,
  sameOptionalDevLaunchGeneration,
  sameOptionalDevLaunchIdentity,
} from "./dev-launch-contract.mjs";
import {
  delay,
  readDescriptor,
} from "./dev-launch-client.mjs";
import {
  observeProcessIdentity as readProcessIdentity,
  observeProcessLiveness,
} from "./process-identity.mjs";
import {
  bindProcessGroupAuthority,
  parseProcessGroupWitnessReady,
} from "./process-group-authority.mjs";
import {
  candidateCleanupAuthority,
  launchRuntimeState,
} from "./dev-launch-retirement.mjs";
import {
  createWindowsJobLease,
  isWindowsJobCandidateMessage,
} from "./windows-process-job.mjs";
import { observeProcessIdentity } from "./dev-launch-descriptor-reclaim.mjs";

const launchChildPath = fileURLToPath(
  new URL("../run-dev-launch-child.mjs", import.meta.url),
);

export function validateRestartRequestAuthority(request, descriptor) {
  if (
    !request ||
    request.schemaVersion !== DEV_LAUNCH_SUPERVISOR_SCHEMA_VERSION ||
    request.protocolVersion !== DEV_LAUNCH_SUPERVISOR_PROTOCOL_VERSION ||
    request.type !== "restart" ||
    !/^[a-f0-9]{64}$/.test(request.requestId) ||
    request.capability !== descriptor.capability ||
    request.worktreeRoot !== descriptor.worktreeRoot ||
    request.channel !== descriptor.channel ||
    !sameDevLaunchGeneration(request.supervisor, descriptor.supervisor)
  ) {
    throw new Error("dev launch restart request does not match current authority");
  }
}

export function validateRestartExpectedLaunch(request, descriptor) {
  if (
    (request.expectedState !== undefined &&
      request.expectedState !== descriptor.state) ||
    !sameDevLaunchGeneration(request.expectedLaunch, descriptor.launch) ||
    !sameOptionalDevLaunchGeneration(
      request.expectedFrontend,
      descriptor.frontend,
    )
  ) {
    throw new Error("dev launch restart request does not match current authority");
  }
}

export function validateParentReloadRequest(
  request,
  descriptor,
  { sourceGeneration, preflightParent, reloadParent },
) {
  if (
    !request ||
    request.schemaVersion !== DEV_LAUNCH_SUPERVISOR_SCHEMA_VERSION ||
    request.protocolVersion !== DEV_LAUNCH_SUPERVISOR_PROTOCOL_VERSION ||
    request.type !== "parent_reload" ||
    !/^[a-f0-9]{64}$/.test(request.requestId) ||
    request.capability !== descriptor.capability ||
    request.worktreeRoot !== descriptor.worktreeRoot ||
    request.channel !== descriptor.channel ||
    !sameDevLaunchGeneration(
      request.expectedSupervisor,
      descriptor.supervisor,
    ) ||
    !sameDevLaunchGeneration(request.expectedLaunch, descriptor.launch) ||
    !sameOptionalDevLaunchGeneration(
      request.expectedFrontend,
      descriptor.frontend,
    ) ||
    typeof preflightParent !== "function" ||
    typeof reloadParent !== "function" ||
    descriptor.sourceGeneration !== sourceGeneration
  ) {
    throw new Error(
      "dev launch parent reload request does not match current authority",
    );
  }
  parseDevLaunchGeneration(
    request.targetSupervisorGeneration,
    "parent reload target generation",
  );
  parseDevLaunchGeneration(
    request.targetSourceGeneration,
    "parent reload target source generation",
  );
  if (request.targetSourceGeneration === sourceGeneration) {
    throw new Error("dev launch parent reload target is already active");
  }
  if (
    request.targetSupervisorGeneration === descriptor.supervisor.generation
  ) {
    throw new Error("dev launch parent reload target supervisor is already active");
  }
}

export function validateRestartTransactionRequest(request, descriptor) {
  if (
    !request ||
    request.schemaVersion !== DEV_LAUNCH_SUPERVISOR_SCHEMA_VERSION ||
    request.protocolVersion !== DEV_LAUNCH_SUPERVISOR_PROTOCOL_VERSION ||
    (request.type !== "restart_status" && request.type !== "restart_ack") ||
    !/^[a-f0-9]{64}$/.test(request.requestId) ||
    request.capability !== descriptor.capability ||
    request.worktreeRoot !== descriptor.worktreeRoot ||
    request.channel !== descriptor.channel ||
    !sameDevLaunchGeneration(request.supervisor, descriptor.supervisor)
  ) {
    throw new Error(
      "dev launch restart transaction request does not match authority",
    );
  }
}

export function sendFrame(connection, value) {
  connection.end(`${JSON.stringify(value)}\n`);
}

export function sendFrameBeforeTransition(connection, value) {
  return new Promise((resolve) => {
    let settled = false;
    const finish = () => {
      if (settled) return;
      settled = true;
      connection.off("error", finish);
      connection.off("close", finish);
      resolve();
    };
    connection.once("error", finish);
    connection.once("close", finish);
    connection.end(`${JSON.stringify(value)}\n`, finish);
  });
}

export function processExit(child) {
  return new Promise((resolve) => {
    child.once("exit", (code, signal) => resolve({ code, signal }));
  });
}

export function spawnLaunchRecord({
  command,
  args,
  spawnOptions,
}) {
  const detached = process.platform !== "win32";
  const child = spawn(command, args, {
    ...spawnOptions,
    detached,
  });
  const spawnedPid = child.pid;
  const identityPromise = Number.isSafeInteger(spawnedPid) && spawnedPid > 0
    ? observeProcessIdentity(spawnedPid)
    : Promise.resolve(null);
  const record = {
    child,
    detached,
    exited: false,
    exit: null,
    exitPromise: null,
    launch: null,
    restarting: false,
    adopted: false,
    identityPromise,
  };
  const exited = processExit(child);
  if (process.platform === "win32") record.windowsJob = createWindowsJobLease(child, identityPromise);
  record.exitPromise = Promise.all([exited, record.windowsJob?.retired]).then(([outcome]) => {
    record.exited = true;
    record.exit = outcome;
    return outcome;
  });
  return record;
}

export async function waitForCandidatePromise(record, promise, label) {
  const remainingMs = record.readinessDeadlineMs - Date.now();
  if (remainingMs <= 0) {
    throw new Error(`${label} readiness deadline expired`);
  }
  let timeout;
  try {
    return await Promise.race([
      promise,
      new Promise((_, reject) => {
        timeout = setTimeout(
          () => reject(new Error(`${label} readiness deadline expired`)),
          remainingMs,
        );
      }),
    ]);
  } finally {
    if (timeout) clearTimeout(timeout);
  }
}

const waitForCandidateReadiness = (record, label) =>
  waitForCandidatePromise(record, record.readyPromise, label);

export function ipcStdio(stdio) {
  if (Array.isArray(stdio)) {
    if (stdio.length > 3) {
      throw new Error("development app stdio already defines an IPC channel");
    }
    return [
      stdio[0] ?? "pipe",
      stdio[1] ?? "pipe",
      stdio[2] ?? "pipe",
      "ipc",
    ];
  }
  const entry = stdio ?? "pipe";
  return [entry, entry, entry, "ipc"];
}

export function configureCandidateHandshake(
  record,
  { channel, generation, parseReady },
) {
  if (!record.child.channel) {
    const error = new Error("dev launch candidate requires an IPC readiness channel");
    record.groupWitnessPromise = Promise.reject(error);
    record.readyPromise = Promise.reject(error);
    record.groupWitnessPromise.catch(() => {});
    record.readyPromise.catch(() => {});
    return;
  }
  let resolveGroup;
  let rejectGroup;
  let resolveReady;
  let rejectReady;
  let groupReported = false;
  let readyReported = false;
  record.groupWitnessPromise = new Promise((resolve, reject) => {
    resolveGroup = resolve;
    rejectGroup = reject;
  });
  record.readyPromise = new Promise((resolve, reject) => {
    resolveReady = resolve;
    rejectReady = reject;
  });
  const cleanup = () => record.child.off("message", onMessage);
  const reject = (error) => {
    cleanup();
    rejectGroup(error);
    rejectReady(error);
  };
  const onMessage = (message) => {
    try {
      if (record.windowsJob && isWindowsJobCandidateMessage(message)) return;
      if (message?.type === "process_group_witness_ready") {
        if (groupReported || readyReported) {
          throw new Error("duplicate or late process group witness readiness");
        }
        const witness = parseProcessGroupWitnessReady(message, {
          schemaVersion: DEV_LAUNCH_SUPERVISOR_SCHEMA_VERSION,
          channel,
          generation,
        });
        groupReported = true;
        resolveGroup(witness);
        return;
      }
      if (!groupReported) {
        throw new Error("candidate readiness preceded its process group witness");
      }
      const ready = parseReady(message);
      readyReported = true;
      cleanup();
      resolveReady(ready);
    } catch (error) {
      reject(error);
    }
  };
  record.child.on("message", onMessage);
  record.exitPromise.then((outcome) => {
    reject(
      new Error(
        outcome.signal
          ? `dev launch candidate exited from signal ${outcome.signal} before readiness`
          : `dev launch candidate exited with code ${outcome.code ?? 1} before readiness`,
      ),
    );
  });
  record.groupWitnessPromise.catch(() => {});
  record.readyPromise.catch(() => {});
}

export async function bindRecordProcessGroup(record) {
  const windowsGroup = record.windowsJob
    ? await waitForCandidatePromise(record, record.windowsJob.authority, "Windows Job")
    : null;
  const { pid: witnessPid } = await waitForCandidatePromise(
    record,
    record.groupWitnessPromise,
    "dev launch process group witness",
  );
  const processGroup = windowsGroup ?? await bindProcessGroupAuthority({
    leader: record.launch,
    witnessPid,
    timeoutMs: CHILD_IDENTITY_TIMEOUT_MS,
    delay,
  });
  record.launch = { ...record.launch, processGroup };
}

export function spawnAppCandidate(
  { command, args = [], spawnOptions = {} },
  channel,
) {
  if (spawnOptions.shell) {
    throw new Error(
      "development activation wrapper does not support shell execution",
    );
  }
  const generation = randomIdentity();
  const record = spawnLaunchRecord({
    command: process.execPath,
    args: [launchChildPath, JSON.stringify({ command, args })],
    spawnOptions: {
      ...spawnOptions,
      env: {
        ...(spawnOptions.env ?? process.env),
        DURE_APP_CHANNEL: channel,
        [DEV_LAUNCH_CHILD_GENERATION_ENV]: generation,
      },
      stdio: ipcStdio(spawnOptions.stdio),
    },
  });
  record.activationGeneration = generation;
  record.cleanupAuthority = candidateCleanupAuthority.activationLease;
  record.readinessDeadlineMs = Date.now() + DEFAULT_CONNECTION_TIMEOUT_MS;
  configureCandidateHandshake(record, {
    channel,
    generation,
    parseReady: (message) =>
      parseDevLaunchChildReady(message, { generation, channel }),
  });
  return record;
}

export async function bindAppCandidateRecord(record, onIdentityBound) {
  await bindLaunchRecord(record);
  await bindRecordProcessGroup(record);
  await onIdentityBound?.(record.launch);
  await waitForCandidateReadiness(record, "development app candidate");
  if (
    await launchRuntimeState(record.launch, "app candidate") !== "active"
  ) {
    throw new Error("development app candidate changed identity after readiness");
  }
  return record;
}

export async function activateLaunchCandidate(record, channel) {
  if (!record.child.channel) {
    throw new Error("development app candidate has no IPC activation channel");
  }
  const transition = new Promise((resolve, reject) => {
    let settled = false;
    const finish = (settle, value) => {
      if (settled) return;
      settled = true;
      cleanup();
      settle(value);
    };
    const onMessage = (message) => {
      try {
        parseDevLaunchChildActivationFailure(message, {
          channel,
          generation: record.activationGeneration,
        });
        finish(
          reject,
          new Error("development app candidate activation failed"),
        );
      } catch (error) {
        finish(reject, error);
      }
    };
    const onDisconnect = () => {
      finish(resolve, { kind: "activated" });
    };
    const cleanup = () => {
      record.child.off("message", onMessage);
      record.child.off("disconnect", onDisconnect);
    };
    record.child.once("message", onMessage);
    record.child.once("disconnect", onDisconnect);
    record.exitPromise.then((outcome) => {
      setImmediate(() => finish(resolve, { kind: "exited", outcome }));
    });
  });
  transition.catch(() => {});
  let timeout;
  try {
    return await Promise.race([
      (async () => {
        await new Promise((resolve, reject) => {
          try {
            record.child.send(
              {
                schemaVersion: DEV_LAUNCH_SUPERVISOR_SCHEMA_VERSION,
                type: "launch_activate",
                channel,
                generation: record.activationGeneration,
              },
              (error) => (error ? reject(error) : resolve()),
            );
          } catch (error) {
            reject(error);
          }
        });
        return transition;
      })(),
      new Promise((_, reject) => {
        timeout = setTimeout(
          () =>
            reject(
              new Error(
                "development app candidate activation acknowledgement timed out",
              ),
            ),
          CHILD_IDENTITY_TIMEOUT_MS,
        );
      }),
    ]);
  } finally {
    if (timeout) clearTimeout(timeout);
  }
}

export async function bindLaunchRecord(
  record,
  {
    generation = record.activationGeneration ?? randomIdentity(),
  } = {},
) {
  const { child } = record;
  if (!Number.isSafeInteger(child.pid) || child.pid <= 0) {
    const error = await new Promise((resolve) => child.once("error", resolve));
    throw error;
  }
  const identity = await Promise.race([
    record.identityPromise,
    record.exitPromise.then(() => null),
  ]);
  if (!identity || record.exited) {
    throw new Error("could not bind the dev child to an exact process identity");
  }
  record.launch = {
    pid: child.pid,
    processIdentity: identity,
    generation,
  };
  return record;
}

export function spawnFrontendRecord(frontendAuthority, channel) {
  const generation = randomIdentity();
  const spawnOptions = {
    ...frontendAuthority.spawnOptions,
    env: {
      ...(frontendAuthority.spawnOptions.env ?? process.env),
      [DEV_LAUNCH_FRONTEND_GENERATION_ENV]: generation,
    },
  };
  const record = spawnLaunchRecord({
    command: frontendAuthority.command,
    args: frontendAuthority.args,
    spawnOptions,
  });
  record.frontendGeneration = generation;
  record.cleanupAuthority = candidateCleanupAuthority.activationLease;
  record.readinessDeadlineMs = Date.now() + DEFAULT_CONNECTION_TIMEOUT_MS;
  configureCandidateHandshake(record, {
    channel,
    generation,
    parseReady: (message) => {
      if (message?.type === "frontend_unavailable") {
        parseDevLaunchFrontendUnavailable(message, { generation, channel });
        const error = new Error(
          "dev launch frontend could not claim its strict port",
        );
        error.code = "DEV_FRONTEND_PORT_CONFLICT";
        throw error;
      }
      return parseDevLaunchFrontendReady(message, { generation, channel });
    },
  });
  return record;
}

export async function bindFrontendRecord(record, onIdentityBound) {
  try {
    await bindLaunchRecord(record, {
      generation: record.frontendGeneration,
    });
    await bindRecordProcessGroup(record);
  } catch (error) {
    // An exited candidate has settled its handshake. Preserve its typed
    // refusal; the caller still proves exact cleanup before convergence.
    if (record.exited) await record.readyPromise;
    throw error;
  }
  await onIdentityBound?.(record.launch);
  await waitForCandidateReadiness(record, "dev launch frontend");
  if (
    await launchRuntimeState(record.launch, "frontend candidate") !== "active"
  ) {
    throw new Error("dev launch frontend changed identity after readiness");
  }
  return record;
}

export async function activateFrontendRecord(record, channel) {
  const frame = {
    schemaVersion: DEV_LAUNCH_SUPERVISOR_SCHEMA_VERSION,
    type: "frontend_activate",
    channel,
    generation: record.frontendGeneration,
  };
  const acknowledgement = new Promise((resolve, reject) => {
    const cleanup = () => {
      record.child.off("message", onMessage);
      record.child.off("disconnect", onDisconnect);
    };
    const onMessage = (message) => {
      try {
        const parsed =
          parseDevLaunchFrontendActivation(message, {
            type: "frontend_activated",
            channel,
            generation: record.frontendGeneration,
          });
        cleanup();
        resolve(parsed);
      } catch (error) {
        cleanup();
        reject(error);
      }
    };
    const onDisconnect = () => {
      cleanup();
      reject(new Error("dev launch frontend disconnected before activation"));
    };
    record.child.once("message", onMessage);
    record.child.once("disconnect", onDisconnect);
    record.exitPromise.then((outcome) => {
      cleanup();
      reject(
        new Error(
          outcome.signal
            ? `dev launch frontend exited from signal ${outcome.signal} before activation`
            : `dev launch frontend exited with code ${outcome.code ?? 1} before activation`,
        ),
      );
    });
  });
  acknowledgement.catch(() => {});
  let timeout;
  try {
    await Promise.race([
      (async () => {
        await new Promise((resolve, reject) => {
          try {
            record.child.send(frame, (error) =>
              error ? reject(error) : resolve(),
            );
          } catch (error) {
            reject(error);
          }
        });
        await acknowledgement;
      })(),
      new Promise((_, reject) => {
        timeout = setTimeout(
          () =>
            reject(
              new Error(
                "dev launch frontend activation acknowledgement timed out",
              ),
            ),
          FRONTEND_ACTIVATION_TIMEOUT_MS,
        );
      }),
    ]);
  } finally {
    if (timeout) clearTimeout(timeout);
  }
}

export async function preflightDevLaunchParentResume({
  home = homedir(),
  worktreeRoot,
  channel,
  sourceGeneration,
  handoff,
}) {
  parseDevLaunchGeneration(sourceGeneration, "preflight source generation");
  const proposal = exactParentHandoff(handoff, { channel, worktreeRoot });
  const descriptor = readDescriptor({ home, channel, worktreeRoot }).value;
  const candidateProcessIdentity = descriptor.state === "preparing"
    ? await readProcessIdentity(process.pid)
    : null;
  const ownsCurrentPreflightCandidate =
    descriptor.state === "preparing" &&
    sameDevLaunchGeneration(descriptor.candidateLaunch, {
      pid: process.pid,
      processIdentity: candidateProcessIdentity,
      generation: process.env[DEV_LAUNCH_CHILD_GENERATION_ENV],
    });
  if (
    proposal.phase !== "exec_pending" ||
    proposal.targetSourceGeneration !== sourceGeneration ||
    proposal.targetSupervisorGeneration === descriptor.supervisor.generation ||
    descriptor.protocolVersion !== DEV_LAUNCH_SUPERVISOR_PROTOCOL_VERSION ||
    (descriptor.state !== "ready" && !ownsCurrentPreflightCandidate) ||
    !descriptor.capabilities.includes(PARENT_RELOAD_CAPABILITY) ||
    !sameDevLaunchIdentity(proposal.previousSupervisor, descriptor.supervisor) ||
    !sameDevLaunchIdentity(proposal.previousLaunch, descriptor.launch) ||
    !sameOptionalDevLaunchIdentity(
      proposal.previousFrontend,
      descriptor.frontend,
    ) ||
    (proposal.previousFrontend !== undefined &&
      !descriptor.capabilities.includes(
        DEV_LAUNCH_FRONTEND_AUTHORITY_CAPABILITY,
      )) ||
    proposal.capability !== redactDevLaunchCapability(descriptor.capability) ||
    await observeProcessLiveness(descriptor.supervisor) !== "active"
  ) {
    throw new Error(
      "target parent cannot resume the exact active supervisor handoff",
    );
  }
  return proposal;
}

