import { spawn } from "node:child_process";
import path from "node:path";
import { qaEnvironmentValue } from "./qa-environment.mjs";
import {
  LIVENESS_WITNESS_FD,
  LIVENESS_WITNESS_WAIT_MS,
  MAX_GRACE_MS,
  OWNED_PROCESS_GROUP_ERROR,
  OWNED_PROCESS_GROUP_SCRIPT,
  STARTUP_HANDSHAKE_SCHEMA,
  STARTUP_HANDSHAKE_WAIT_MS,
  boundedDiagnostic,
  exactGenerationIsLive,
  exactKernelStartMarker,
  kernelStartMarker,
  positiveInteger,
  processMetadataId,
  processStartMarker,
  sleep,
} from "./owned-process-kernel-identity.mjs";
import { ledgerProcess } from "./owned-process-ledger.mjs";

export function inheritedLivenessWitness(child) {
  const stream = child.stdio?.[LIVENESS_WITNESS_FD];
  if (!stream) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: liveness witness pipe was not created`,
    );
  }
  stream.resume();
  let closed = false;
  let failure;
  const closure = new Promise((resolve) => {
    const close = () => {
      closed = true;
      resolve();
    };
    stream.once("end", close);
    stream.once("close", close);
    stream.once("error", (error) => {
      failure = error;
      resolve();
    });
  });
  return {
    async assertClosedWithin(timeoutMs = LIVENESS_WITNESS_WAIT_MS) {
      if (!closed && !failure) {
        await Promise.race([closure, sleep(timeoutMs)]);
      }
      if (failure) {
        stream.destroy();
        throw new Error(
          `${OWNED_PROCESS_GROUP_ERROR}: liveness witness failed`,
          { cause: failure },
        );
      }
      if (!closed) {
        stream.destroy();
        throw new Error(
          `${OWNED_PROCESS_GROUP_ERROR}: inherited liveness witness remains ` +
            `open after the process-group leader exited`,
        );
      }
    },
  };
}

export function startupLeaderFromMessage(message, expectedPid) {
  const pid = positiveInteger(message?.pid, "startup leader pid");
  if (
    message?.schema !== STARTUP_HANDSHAKE_SCHEMA ||
    message?.kind !== "leader-identity" ||
    pid !== positiveInteger(expectedPid, "expected startup leader pid")
  ) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: invalid startup leader handshake`,
    );
  }
  const leader = {
    groupId: processMetadataId(
      message.groupId,
      "startup leader process group",
    ),
    kernelStartMarker: exactKernelStartMarker(
      message.kernelStartMarker,
      "startup leader kernel start marker",
      "startup identity",
    ),
    parentPid: processMetadataId(
      message.parentPid,
      "startup leader parent",
    ),
    pid,
    sessionId: processMetadataId(
      message.sessionId,
      "startup leader session",
    ),
    startMarker: processStartMarker(
      message.startMarker,
      "startup leader start marker",
    ),
  };
  if (leader.groupId !== pid) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: startup leader is not its process-group leader`,
    );
  }
  return leader;
}

function commandGateFromMessage(message, leader) {
  const pid = positiveInteger(message?.pid, "command gate pid");
  if (
    message?.schema !== STARTUP_HANDSHAKE_SCHEMA ||
    message?.kind !== "command-gate-identity" ||
    message?.leaderPid !== leader.pid ||
    message?.leaderKernelStartMarker !== leader.kernelStartMarker ||
    pid === leader.pid
  ) {
    throw new Error(
      `${OWNED_PROCESS_GROUP_ERROR}: invalid command gate handshake`,
    );
  }
  return { pid };
}

export function startupLaunchOwnerFromEnvironment(environment) {
  return {
    kernelStartMarker: exactKernelStartMarker(
      qaEnvironmentValue(
        environment,
        "LAUNCH_OWNER_KERNEL_START_MARKER",
      ),
      "startup launch owner kernel start marker",
      "startup identity",
    ),
    pid: positiveInteger(
      qaEnvironmentValue(environment, "LAUNCH_OWNER_PID"),
      "startup launch owner pid",
    ),
    startMarker: processStartMarker(
      qaEnvironmentValue(environment, "LAUNCH_OWNER_START_MARKER"),
      "startup launch owner start marker",
    ),
  };
}

export function waitForLeadStartupIdentity(child) {
  return new Promise((resolve, reject) => {
    let settled = false;
    const finish = (error, message) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      child.off("disconnect", onDisconnect);
      child.off("error", onError);
      child.off("exit", onExit);
      child.off("message", onMessage);
      if (error) reject(error);
      else resolve(message);
    };
    const onDisconnect = () => {
      finish(
        new Error(
          `${OWNED_PROCESS_GROUP_ERROR}: startup identity channel closed`,
        ),
      );
    };
    const onError = (error) => finish(error);
    const onExit = () => {
      finish(
        new Error(
          `${OWNED_PROCESS_GROUP_ERROR}: startup leader exited before publishing its identity`,
        ),
      );
    };
    const onMessage = (message) => finish(null, message);
    const timer = setTimeout(() => {
      finish(
        new Error(
          `${OWNED_PROCESS_GROUP_ERROR}: startup leader identity timed out`,
        ),
      );
    }, STARTUP_HANDSHAKE_WAIT_MS);
    child.once("disconnect", onDisconnect);
    child.once("error", onError);
    child.once("exit", onExit);
    child.once("message", onMessage);
  });
}

export function acknowledgeLeadStartup(child, leader, launchOwner) {
  return new Promise((resolve, reject) => {
    if (!child.connected) {
      reject(
        new Error(
          `${OWNED_PROCESS_GROUP_ERROR}: startup identity channel is unavailable`,
        ),
      );
      return;
    }
    child.send(
      {
        kernelStartMarker: leader.kernelStartMarker,
        kind: "descriptor-ready",
        launchOwnerKernelStartMarker:
          launchOwner.kernelStartMarker,
        launchOwnerPid: launchOwner.pid,
        launchOwnerStartMarker: launchOwner.startMarker,
        pid: leader.pid,
        schema: STARTUP_HANDSHAKE_SCHEMA,
        supervisorPid: process.pid,
      },
      (error) => {
        if (error) reject(error);
        else resolve();
      },
    );
  });
}

function acknowledgeCommandGate(child, leader, gate) {
  return new Promise((resolve, reject) => {
    if (!child.connected) {
      reject(
        new Error(
          `${OWNED_PROCESS_GROUP_ERROR}: command gate channel is unavailable`,
        ),
      );
      return;
    }
    child.send(
      {
        kernelStartMarker: gate.kernelStartMarker,
        kind: "command-gate-ready",
        leaderKernelStartMarker: leader.kernelStartMarker,
        leaderPid: leader.pid,
        pid: gate.pid,
        schema: STARTUP_HANDSHAKE_SCHEMA,
      },
      (error) => {
        if (error) reject(error);
        else resolve();
      },
    );
  });
}

export function publishLeadStartupIdentity(leader, launchOwner) {
  return new Promise((resolve, reject) => {
    if (typeof process.send !== "function" || !process.connected) {
      reject(
        new Error(
          `${OWNED_PROCESS_GROUP_ERROR}: startup identity channel is unavailable`,
        ),
      );
      return;
    }
    let settled = false;
    const finish = (error) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      process.off("disconnect", onDisconnect);
      process.off("message", onMessage);
      if (error) {
        reject(error);
        return;
      }
      resolve();
    };
    const onDisconnect = () => {
      finish(
        new Error(
          `${OWNED_PROCESS_GROUP_ERROR}: startup identity channel closed before readiness`,
        ),
      );
    };
    const onMessage = (message) => {
      if (
        message?.schema !== STARTUP_HANDSHAKE_SCHEMA ||
        message?.kind !== "descriptor-ready" ||
        message?.pid !== leader.pid ||
        message?.kernelStartMarker !== leader.kernelStartMarker ||
        message?.supervisorPid !== leader.parentPid ||
        message?.launchOwnerPid !== launchOwner.pid ||
        message?.launchOwnerStartMarker !==
          launchOwner.startMarker ||
        message?.launchOwnerKernelStartMarker !==
          launchOwner.kernelStartMarker
      ) {
        finish(
          new Error(
            `${OWNED_PROCESS_GROUP_ERROR}: invalid startup readiness acknowledgement`,
          ),
        );
        return;
      }
      finish();
    };
    const timer = setTimeout(() => {
      finish(
        new Error(
          `${OWNED_PROCESS_GROUP_ERROR}: startup readiness acknowledgement timed out`,
        ),
      );
    }, STARTUP_HANDSHAKE_WAIT_MS);
    process.once("disconnect", onDisconnect);
    process.once("message", onMessage);
    process.send(
      {
        ...ledgerProcess(leader),
        kind: "leader-identity",
        schema: STARTUP_HANDSHAKE_SCHEMA,
      },
      (error) => {
        if (error) finish(error);
      },
    );
  });
}

export function publishCommandGateIdentity(gate, leader) {
  return new Promise((resolve, reject) => {
    if (typeof process.send !== "function" || !process.connected) {
      reject(
        new Error(
          `${OWNED_PROCESS_GROUP_ERROR}: command gate channel is unavailable`,
        ),
      );
      return;
    }
    let settled = false;
    const finish = (error) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      process.off("disconnect", onDisconnect);
      process.off("message", onMessage);
      if (error) reject(error);
      else resolve();
    };
    const onDisconnect = () => {
      finish(
        new Error(
          `${OWNED_PROCESS_GROUP_ERROR}: command gate channel closed before readiness`,
        ),
      );
    };
    const onMessage = (message) => {
      let valid =
        message?.schema === STARTUP_HANDSHAKE_SCHEMA &&
        message?.kind === "command-gate-ready" &&
        message?.pid === gate.pid &&
        message?.leaderPid === leader.pid &&
        message?.leaderKernelStartMarker === leader.kernelStartMarker;
      try {
        exactKernelStartMarker(
          message?.kernelStartMarker,
          "admitted command gate kernel start marker",
          "command admission",
        );
      } catch {
        valid = false;
      }
      if (!valid) {
        finish(
          new Error(
            `${OWNED_PROCESS_GROUP_ERROR}: invalid command gate readiness acknowledgement`,
          ),
        );
        return;
      }
      finish();
    };
    const timer = setTimeout(() => {
      finish(
        new Error(
          `${OWNED_PROCESS_GROUP_ERROR}: command gate readiness timed out`,
        ),
      );
    }, STARTUP_HANDSHAKE_WAIT_MS);
    process.once("disconnect", onDisconnect);
    process.once("message", onMessage);
    process.send(
      {
        kind: "command-gate-identity",
        leaderKernelStartMarker: leader.kernelStartMarker,
        leaderPid: leader.pid,
        pid: gate.pid,
        schema: STARTUP_HANDSHAKE_SCHEMA,
      },
      (error) => {
        if (error) finish(error);
      },
    );
  });
}

export function waitForLeadCommandOutcome(child, leader, onCommandGate) {
  return new Promise((resolve) => {
    let settled = false;
    const finish = (result) => {
      if (settled) return;
      settled = true;
      child.off("disconnect", onDisconnect);
      child.off("error", onError);
      child.off("exit", onExit);
      child.off("message", onMessage);
      resolve(result);
    };
    const protocolFailure = (message, cause) => ({
      signal: null,
      spawnError: new Error(
        `${OWNED_PROCESS_GROUP_ERROR}: ${message}`,
        cause ? { cause } : undefined,
      ),
      status: null,
    });
    const onDisconnect = () => {
      finish(
        protocolFailure(
          "startup identity channel closed before command outcome",
        ),
      );
    };
    const onError = (error) => {
      finish(protocolFailure("startup identity channel failed", error));
    };
    const onExit = (status, signal) => {
      finish({ signal, spawnError: null, status });
    };
    let commandGateReady = false;
    let commandGatePending = false;
    const onMessage = (message) => {
      if (message?.kind === "command-gate-identity") {
        if (commandGatePending || commandGateReady) {
          finish(protocolFailure("command gate identity was repeated"));
          return;
        }
        let gate;
        try {
          gate = commandGateFromMessage(message, leader);
        } catch (error) {
          finish(protocolFailure("invalid command gate identity", error));
          return;
        }
        commandGatePending = true;
        void Promise.resolve(onCommandGate(gate))
          .then((admittedGate) => {
            if (admittedGate?.pid !== gate.pid) {
              throw new Error(
                `${OWNED_PROCESS_GROUP_ERROR}: command gate admission returned a different process`,
              );
            }
            return acknowledgeCommandGate(child, leader, admittedGate);
          })
          .then(() => {
            commandGatePending = false;
            commandGateReady = true;
          })
          .catch((error) => {
            finish(
              protocolFailure(
                `command gate admission failed: ${boundedDiagnostic(error)}`,
                error,
              ),
            );
          });
        return;
      }
      if (
        message?.schema !== STARTUP_HANDSHAKE_SCHEMA ||
        message?.kind !== "command-outcome" ||
        message?.pid !== leader.pid ||
        message?.kernelStartMarker !== leader.kernelStartMarker
      ) {
        finish(protocolFailure("invalid command outcome handshake"));
        return;
      }
      const status = message.status;
      const signal = message.signal;
      if (
        !(
          status === null ||
          (Number.isSafeInteger(status) && status >= 0 && status <= 255)
        ) ||
        !(signal === null || typeof signal === "string")
      ) {
        finish(protocolFailure("invalid command outcome payload"));
        return;
      }
      let spawnError = null;
      if (message.spawnError !== null) {
        const code = message.spawnError?.code;
        const detail = message.spawnError?.message;
        if (
          !(code === undefined || typeof code === "string") ||
          typeof detail !== "string" ||
          detail.length === 0 ||
          detail.length > 512
        ) {
          finish(protocolFailure("invalid command spawn failure payload"));
          return;
        }
        spawnError = new Error(detail);
        if (code !== undefined) spawnError.code = code;
      }
      if ((!commandGateReady || commandGatePending) && !spawnError) {
        finish(protocolFailure("command outcome preceded gate admission"));
        return;
      }
      finish({ signal, spawnError, status });
    };
    child.once("disconnect", onDisconnect);
    child.once("error", onError);
    child.once("exit", onExit);
    child.on("message", onMessage);
  });
}

export function publishLeadCommandOutcome(leader, result) {
  return new Promise((resolve, reject) => {
    if (typeof process.send !== "function" || !process.connected) {
      reject(
        new Error(
          `${OWNED_PROCESS_GROUP_ERROR}: startup identity channel is unavailable`,
        ),
      );
      return;
    }
    process.send(
      {
        kernelStartMarker: leader.kernelStartMarker,
        kind: "command-outcome",
        pid: leader.pid,
        schema: STARTUP_HANDSHAKE_SCHEMA,
        signal: result.signal,
        spawnError: result.spawnError
          ? {
              ...(typeof result.spawnError.code === "string"
                ? { code: result.spawnError.code }
                : {}),
              message: String(result.spawnError.message).slice(0, 512),
            }
          : null,
        status: result.status,
      },
      (error) => {
        if (error) reject(error);
        else resolve();
      },
    );
  });
}

export function waitForSupervisorDisconnect() {
  if (!process.connected) return Promise.resolve();
  return new Promise((resolve) => {
    process.once("disconnect", resolve);
  });
}

function launchDisconnectedSupervisorCleanup(
  descriptorPath,
  expectedSupervisorPid,
  launchOwner,
) {
  return new Promise((_resolve, reject) => {
    const cleanup = spawn(
      process.execPath,
      [
        OWNED_PROCESS_GROUP_SCRIPT,
        "terminate-after-owner-exit",
        path.resolve(descriptorPath),
        String(expectedSupervisorPid),
        String(launchOwner.pid),
        launchOwner.startMarker,
        launchOwner.kernelStartMarker,
      ],
      {
        cwd: process.cwd(),
        detached: true,
        env: process.env,
        stdio: ["ignore", "ignore", "inherit"],
      },
    );
    cleanup.once("error", reject);
    cleanup.once("close", (status, signal) => {
      reject(
        new Error(
          `${OWNED_PROCESS_GROUP_ERROR}: disconnected supervisor cleanup returned ` +
            `with status ${String(status)} and signal ${String(signal)}`,
        ),
      );
    });
  });
}

export async function awaitDisconnectedSupervisorCleanup(
  descriptorPath,
  expectedSupervisorPid,
  launchOwner,
  processController,
) {
  let observationFailureLogged = false;
  for (;;) {
    try {
      if (
        !exactGenerationIsLive(
          launchOwner,
          processController,
        )
      ) {
        break;
      }
      observationFailureLogged = false;
    } catch (error) {
      if (!observationFailureLogged) {
        console.error(
          `${OWNED_PROCESS_GROUP_ERROR}: launch owner observation failed while awaiting cleanup authority: ${
            error instanceof Error ? error.message : String(error)
          }`,
        );
        observationFailureLogged = true;
      }
    }
    await sleep(100);
  }
  try {
    await launchDisconnectedSupervisorCleanup(
      descriptorPath,
      expectedSupervisorPid,
      launchOwner,
    );
  } catch (error) {
    console.error(
      `${OWNED_PROCESS_GROUP_ERROR}: disconnected cleanup successor returned before retiring the exact lead; preserving the liveness witness: ${
        error instanceof Error ? error.message : String(error)
      }`,
    );
    // Success retires this process with SIGKILL, so any observed successor
    // return is failure. Stop the exact lead and keep its inherited witness
    // open; only external descriptor-authorized recovery may resume or retire
    // it after the supervisor preserves the evidence root.
    process.kill(process.pid, "SIGSTOP");
    for (;;) await sleep(MAX_GRACE_MS);
  }
}
