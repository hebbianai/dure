import { chmodSync } from "node:fs";
import { createServer } from "node:net";
import {
  DEV_LAUNCH_PARENT_HANDOFF_PROTOCOL_VERSION,
  DEV_LAUNCH_SUPERVISOR_PROTOCOL_VERSION,
  DEV_LAUNCH_SUPERVISOR_SCHEMA_VERSION,
  MAX_FRAME_BYTES,
  parentGenerationFrame,
  redactDevLaunchCapability,
  sameDevLaunchGeneration,
  sameOptionalDevLaunchGeneration,
  validateParentGenerationProbeRequest,
} from "./dev-launch-contract.mjs";
import {
  launchRetired,
  launchRuntimeState,
  retireOwnedLaunch,
} from "./dev-launch-retirement.mjs";
import {
  frontendReady,
  listen,
  unlinkExactSocket,
  waitForServerClose,
} from "./dev-launch-descriptor-reclaim.mjs";
import {
  sendFrame,
  sendFrameBeforeTransition,
  spawnAppCandidate,
  validateParentReloadRequest,
  validateRestartExpectedLaunch,
  validateRestartRequestAuthority,
  validateRestartTransactionRequest,
} from "./dev-launch-candidate-runtime.mjs";

export function createControlServer(session, frontendMonitor) {
  const {
    worktreeRoot,
    channel,
    command,
    args,
    spawnOptions,
    frontendAuthority,
    sourceGeneration,
    preflightParent,
    reloadParent,
    restartSettlementTimeoutMs,
    capability,
    supervisor,
    socketPath,
    restartTransactions,
    stopController,
    descriptorValue,
    lifecycleAuthorityIsCurrent,
    requireLifecycleAuthority,
    commitDescriptor,
    beginTransition,
    observeLifecycle,
    enterStopping,
    rememberRestartTransaction,
    pendingRestart,
    waitForTerminalObservation,
    hasUnobservedTerminalRestart,
    raceOwnedLaunchWithStop,
    bindOwnedAppCandidate,
    activateOwnedAppCandidate,
    publishAppCandidate,
    runOwnedPreparation,
    finishFromLaunchExit,
  } = session;
  const {
    ensureFrontendReady,
    prepareNextLaunch,
    requireAdmittedFrontendReady,
    requireLaunchActive,
    requireRestartSettlementDeadline,
  } = frontendMonitor;
  const controlConnections = new Set();
  const server = createServer((connection) => {
    controlConnections.add(connection);
    connection.once("close", () => controlConnections.delete(connection));
    let body = "";
    connection.on("error", () => connection.destroy());
    connection.setEncoding("utf8");
    connection.on("data", async (chunk) => {
      body += chunk;
      if (Buffer.byteLength(body) > MAX_FRAME_BYTES) {
        connection.removeAllListeners("data");
        sendFrame(connection, {
          schemaVersion: DEV_LAUNCH_SUPERVISOR_SCHEMA_VERSION,
          protocolVersion: DEV_LAUNCH_SUPERVISOR_PROTOCOL_VERSION,
          type: "restart_rejected",
          reason: "dev launch restart request is too large",
        });
        return;
      }
      const newline = body.indexOf("\n");
      if (newline === -1) return;
      connection.removeAllListeners("data");
      let request;
      let parentReloadRequest = false;
      let parentGenerationProbe = false;
      try {
        request = JSON.parse(body.slice(0, newline));
        parentGenerationProbe = request.type === "parent_generation_probe";
        if (parentGenerationProbe) {
          if (
            !session.activated ||
            session.stopping ||
            session.activeTransition ||
            session.candidate ||
            session.frontendCandidate
          ) {
            throw new Error("dev launch supervisor generation is transitioning");
          }
          const authority = observeLifecycle("parent_generation_probe");
          const observed = authority.published;
          validateParentGenerationProbeRequest(request, observed);
          let generationReady;
          try {
            generationReady =
              await launchRuntimeState(observed.launch, "launch") ===
                "active" &&
              (!frontendAuthority ||
                await frontendReady(frontendAuthority, observed.frontend));
          } catch (error) {
            if (!lifecycleAuthorityIsCurrent(authority)) {
              throw new Error(
                "dev launch supervisor generation changed during proof",
              );
            }
            throw error;
          }
          if (!lifecycleAuthorityIsCurrent(authority)) {
            throw new Error(
              "dev launch supervisor generation changed during proof",
            );
          }
          if (!generationReady) {
            throw new Error(
              "dev launch supervisor generation is no longer ready",
            );
          }
          sendFrame(connection, parentGenerationFrame(observed));
          return;
        }
        if (
          request.type === "restart_status" ||
          request.type === "restart_ack"
        ) {
          validateRestartTransactionRequest(request, session.published);
          const transaction = restartTransactions.get(request.requestId);
          if (!transaction) {
            throw new Error("dev launch restart transaction is unavailable");
          }
          if (request.type === "restart_ack") {
            if (
              transaction.response.type !== "restart_receipt" &&
              transaction.response.type !== "restart_rejected"
            ) {
              throw new Error("dev launch restart transaction is not terminal");
            }
            transaction.finishObservation?.();
            sendFrame(connection, {
              schemaVersion: DEV_LAUNCH_SUPERVISOR_SCHEMA_VERSION,
              protocolVersion: DEV_LAUNCH_SUPERVISOR_PROTOCOL_VERSION,
              type: "restart_acknowledged",
              requestId: request.requestId,
              worktreeRoot,
              channel,
              supervisor,
            });
            return;
          }
          sendFrame(connection, transaction.response);
          return;
        }
        parentReloadRequest = request.type === "parent_reload";
        if (parentReloadRequest) {
          validateParentReloadRequest(request, session.published, {
            sourceGeneration,
            preflightParent,
            reloadParent,
          });
        } else {
          validateRestartRequestAuthority(request, session.published);
          const retained = restartTransactions.get(request.requestId)?.response;
          if (retained) {
            if (
              !sameDevLaunchGeneration(
                request.expectedLaunch,
                retained.previousLaunch,
              ) ||
              !sameOptionalDevLaunchGeneration(
                request.expectedFrontend,
                retained.previousFrontend,
              )
            ) {
              throw new Error(
                "dev launch restart request id is bound to another predecessor",
              );
            }
            sendFrame(connection, retained);
            return;
          }
          validateRestartExpectedLaunch(request, session.published);
        }
        if (
          !session.activated ||
          session.stopping ||
          session.activeTransition ||
          (parentReloadRequest && hasUnobservedTerminalRestart()) ||
          session.candidate ||
          session.frontendCandidate ||
          !session.current ||
          session.current.exited
        ) {
          throw new Error(
            session.retirementFailure
              ? `dev launch retirement pending: ${session.retirementFailure.message}`
              : "dev launch supervisor is busy",
          );
        }
      } catch (error) {
        sendFrame(connection, {
          schemaVersion: DEV_LAUNCH_SUPERVISOR_SCHEMA_VERSION,
          protocolVersion: DEV_LAUNCH_SUPERVISOR_PROTOCOL_VERSION,
          type: parentReloadRequest
            ? "parent_reload_rejected"
            : parentGenerationProbe
              ? "parent_generation_rejected"
              : "restart_rejected",
          requestId: request?.requestId,
          reason: error.message,
          destructiveBoundaryCrossed:
            request?.type === "restart_status" ||
            request?.type === "restart_ack"
              ? null
              : false,
        });
        return;
      }

      const previous = session.current;
      const previousFrontend = session.frontendRecord?.launch;
      if (parentReloadRequest) {
        const admissionFlushed = sendFrameBeforeTransition(connection, {
          schemaVersion: DEV_LAUNCH_SUPERVISOR_SCHEMA_VERSION,
          protocolVersion: DEV_LAUNCH_SUPERVISOR_PROTOCOL_VERSION,
          type: "parent_reload_admitted",
          requestId: request.requestId,
          worktreeRoot,
          channel,
          previousSupervisor: supervisor,
          previousLaunch: previous.launch,
          ...(previousFrontend
            ? { previousFrontend }
            : {}),
          targetSupervisorGeneration: request.targetSupervisorGeneration,
          targetSourceGeneration: request.targetSourceGeneration,
        });
        beginTransition("parent_reload", async (authority) => {
          await admissionFlushed;
          let destructiveBoundaryCrossed = false;
          let predecessorRetired = false;
          let restored = null;
          const handoff = (phase) => ({
            schemaVersion: DEV_LAUNCH_SUPERVISOR_SCHEMA_VERSION,
            protocolVersion: DEV_LAUNCH_PARENT_HANDOFF_PROTOCOL_VERSION,
            type: "parent_handoff",
            requestId: request.requestId,
            worktreeRoot,
            channel,
            capability: redactDevLaunchCapability(capability),
            previousSupervisor: supervisor,
            previousLaunch: previous.launch,
            ...(previousFrontend
              ? { previousFrontend }
              : {}),
            targetSupervisorGeneration: request.targetSupervisorGeneration,
            targetSourceGeneration: request.targetSourceGeneration,
            phase,
            committedAtMs: Date.now(),
          });
          const publishHandoff = (phase) => {
            const parentHandoff = handoff(phase);
            const next = {
              ...session.published,
              state: "handoff",
              launch: null,
              ...(frontendAuthority
                ? { frontend: previousFrontend ?? null }
                : {}),
              handoff: parentHandoff,
              publishedAtMs: Date.now(),
            };
            commitDescriptor(next, { authority });
            session.handoffCommitted = true;
            return parentHandoff;
          };
          const publishFailure = (
            error,
            recoveredLaunch,
            frontendIsReady,
            cleanupLaunch,
            commitAuthority = authority,
          ) => {
            const parentReloadFailure = {
              type: "parent_reload_failure",
              requestId: request.requestId,
              targetSupervisorGeneration:
                request.targetSupervisorGeneration,
              targetSourceGeneration: request.targetSourceGeneration,
              destructiveBoundaryCrossed,
              reason: error.message,
              failedAtMs: Date.now(),
              ...(recoveredLaunch ? { recoveredLaunch } : {}),
            };
            const next = {
              ...descriptorValue({
                state:
                  recoveredLaunch && frontendIsReady && !cleanupLaunch
                    ? "ready"
                    : "preparing",
                launch: recoveredLaunch,
                candidateLaunch: cleanupLaunch,
                frontend: previousFrontend ?? null,
                activation: session.published.activation,
              }),
              parentReloadFailure,
            };
            commitDescriptor(next, {
              authority: commitAuthority,
              publishedRecords: [restored],
            });
          };
          const publishRollbackFailure = (error, cleanupLaunch) => {
            const durableHandoff = session.published.state === "handoff"
              ? session.published.handoff
              : handoff("exec_pending");
            const next = {
              ...descriptorValue({
                state: "handoff",
                launch: null,
                candidateLaunch: cleanupLaunch,
                frontend: previousFrontend ?? null,
                handoff: durableHandoff,
                activation: session.published.activation,
              }),
              parentReloadFailure: {
                type: "parent_reload_failure",
                requestId: request.requestId,
                targetSupervisorGeneration:
                  request.targetSupervisorGeneration,
                targetSourceGeneration: request.targetSourceGeneration,
                destructiveBoundaryCrossed: true,
                reason: error.message,
                failedAtMs: Date.now(),
              },
            };
            commitDescriptor(next, {
              authority,
              publishedRecords: [restored],
            });
            session.handoffCommitted = true;
          };
          const publishStoppedFailure = () => {
            if (!session.stopAuthority || destructiveBoundaryCrossed || session.handoffCommitted) return;
            try {
              // Cancellation is observable before cleanup finishes, while the
              // durable descriptor retains the exact pending cleanup owner.
              publishFailure(
                new Error("dev launch supervisor is stopping"),
                previous.launch,
                false,
                session.published.candidateLaunch,
                session.stopAuthority,
              );
            } catch (error) {
              session.finish({ code: 1, signal: null, error });
            }
          };
          stopController.signal.addEventListener("abort", publishStoppedFailure, { once: true });
          try {
            if (stopController.signal.aborted) {
              publishStoppedFailure();
              return;
            }
            const preflight = await raceOwnedLaunchWithStop(
              Promise.resolve().then(() =>
                preflightParent(
                  request.targetSourceGeneration,
                  handoff("exec_pending"),
                  stopController.signal,
                ),
              ),
            );
            if (preflight.kind === "cancelled") {
              throw new Error("dev launch supervisor is stopping");
            }
            const prerequisite = preflight.value;
            requireLifecycleAuthority(authority);
            if (prerequisite) {
              const prepared = await runOwnedPreparation(
                prerequisite,
                authority,
              );
              if (prepared.kind === "cancelled") {
                throw new Error("dev launch supervisor is stopping");
              }
            }
            if (session.stopping) {
              throw new Error("dev launch supervisor is stopping");
            }
            requireLifecycleAuthority(authority);
            const handoffFrontendReady = !frontendAuthority ||
              (previousFrontend &&
                await frontendReady(frontendAuthority, previousFrontend));
            requireLifecycleAuthority(authority);
            if (!handoffFrontendReady) {
              throw new Error(
                "dev launch parent handoff lost its admitted frontend generation",
              );
            }
            requireLifecycleAuthority(authority);
            await retireOwnedLaunch(previous, {
              requireActive: true,
              onRetirementCommitted: () => {
                publishHandoff("retiring");
                destructiveBoundaryCrossed = true;
              },
            });
            requireLifecycleAuthority(authority);
            predecessorRetired = await launchRetired(previous);
            if (!predecessorRetired) {
              throw new Error(
                "dev launch predecessor retirement was not proven",
              );
            }
            requireLifecycleAuthority(authority);
            const committed = publishHandoff("exec_pending");
            await closeControlEndpoint();
            requireLifecycleAuthority(authority);
            unlinkExactSocket(socketPath);
            requireLifecycleAuthority(authority);
            reloadParent(committed);
            throw new Error("dev launch parent reload returned without exec");
          } catch (error) {
            if (session.stopping) {
              publishStoppedFailure();
              return;
            }
            if (predecessorRetired) {
              try {
                restored = spawnAppCandidate(
                  { command, args, spawnOptions },
                  channel,
                );
                session.candidate = restored;
                const binding = await bindOwnedAppCandidate(restored, () => {
                  publishRollbackFailure(error, restored.launch);
                });
                if (binding.kind === "cancelled") return;
                requireLifecycleAuthority(authority);
                await requireAdmittedFrontendReady(
                  "predecessor recovery",
                  authority,
                );
                const activation = await activateOwnedAppCandidate(restored);
                if (activation.kind === "cancelled") return;
                requireLifecycleAuthority(authority);
                await requireAdmittedFrontendReady(
                  "predecessor recovery",
                  authority,
                );
                await requireLaunchActive(
                  restored,
                  "predecessor recovery",
                  authority,
                );
                session.current = restored;
                session.candidate = null;
                if (!server.listening) {
                  await listen(server, socketPath);
                  requireLifecycleAuthority(authority);
                  if (process.platform !== "win32") chmodSync(socketPath, 0o600);
                }
                await requireAdmittedFrontendReady(
                  "predecessor recovery commit",
                  authority,
                );
                await requireLaunchActive(
                  restored,
                  "predecessor recovery commit",
                  authority,
                );
                publishFailure(
                  error,
                  restored.launch,
                  true,
                );
                session.handoffCommitted = false;
                restored.exitPromise.then(async (outcome) => {
                  const transition = session.activeTransition;
                  if (transition) await transition.transaction;
                  if (
                    !restored.restarting &&
                    session.current === restored &&
                    !session.stopping
                  ) {
                    const observation = observeLifecycle(
                      "restored_launch_exit",
                    );
                    finishFromLaunchExit(restored, outcome, observation);
                  }
                });
              } catch (recoveryError) {
                let failure = new Error(
                  `${error.message}; predecessor relaunch failed: ${recoveryError.message}`,
                );
                try {
                  publishRollbackFailure(failure, restored?.launch);
                } catch (publicationError) {
                  failure = new Error(
                    `${failure.message}; failure publication failed: ${publicationError.message}`,
                  );
                }
                enterStopping();
                session.finish({ code: 1, signal: null, error: failure });
              }
            } else if (destructiveBoundaryCrossed || session.handoffCommitted) {
              let failure = new Error(
                `${error.message}; predecessor retirement was not proven, so relaunch was refused`,
              );
              try {
                publishRollbackFailure(failure);
              } catch (publicationError) {
                failure = new Error(
                  `${failure.message}; failure publication failed: ${publicationError.message}`,
                );
              }
              enterStopping();
              session.finish({ code: 1, signal: null, error: failure });
            } else {
              let failure = error;
              try {
                publishFailure(
                  failure,
                  previous.launch,
                  true,
                );
              } catch (publicationError) {
                failure = new Error(
                  `${failure.message}; predecessor authority projection failed: ${publicationError.message}`,
                );
                enterStopping();
                session.finish({ code: 1, signal: null, error: failure });
              }
            }
          } finally {
            stopController.signal.removeEventListener("abort", publishStoppedFailure);
          }
        });
        return;
      }
      rememberRestartTransaction(
        request.requestId,
        pendingRestart(
          request.requestId,
          previous.launch,
          session.frontendRecord?.launch,
          "preparing",
        ),
      );
      const admissionFlushed = sendFrameBeforeTransition(connection, {
        schemaVersion: DEV_LAUNCH_SUPERVISOR_SCHEMA_VERSION,
        protocolVersion: DEV_LAUNCH_SUPERVISOR_PROTOCOL_VERSION,
        type: "restart_admitted",
        requestId: request.requestId,
        worktreeRoot,
        channel,
        supervisor,
        previousLaunch: previous.launch,
        ...(session.frontendRecord?.launch
          ? { previousFrontend: session.frontendRecord.launch }
          : {}),
      });
      beginTransition("restart", async (authority) => {
        const settlementDeadlineMs =
          Date.now() + restartSettlementTimeoutMs;
        await admissionFlushed;
        let destructiveBoundaryCrossed = false;
        let replacement = null;
        let candidatePublished = false;
        try {
          const prepared = await prepareNextLaunch(
            authority,
            settlementDeadlineMs,
          );
          if (prepared.kind === "cancelled") return;
          requireLifecycleAuthority(authority);
          const frontend = await ensureFrontendReady(authority);
          if (frontend?.kind === "cancelled") return;
          requireLifecycleAuthority(authority);
          requireRestartSettlementDeadline(settlementDeadlineMs);
          replacement = spawnAppCandidate(
            { command, args, spawnOptions },
            channel,
          );
          session.candidate = replacement;
          const binding = await bindOwnedAppCandidate(replacement, () => {
            publishAppCandidate(replacement, previous.launch, authority);
            candidatePublished = true;
          });
          if (binding.kind === "cancelled") return;
          requireLifecycleAuthority(authority);
          await requireAdmittedFrontendReady("restart candidate", authority);
          await requireLaunchActive(
            replacement,
            "restart candidate before predecessor retirement",
            authority,
          );
          requireRestartSettlementDeadline(settlementDeadlineMs);
          await retireOwnedLaunch(previous, {
            requireActive: true,
            onRetirementCommitted: () => {
              requireRestartSettlementDeadline(settlementDeadlineMs);
              const retiring = descriptorValue({
                state: "preparing",
                launch: previous.launch,
                candidateLaunch: replacement.launch,
                frontend: session.frontendRecord?.launch ?? null,
                activation: session.published.activation,
              });
              commitDescriptor(retiring, {
                authority,
                publishedRecords: [replacement],
              });
              destructiveBoundaryCrossed = true;
              rememberRestartTransaction(
                request.requestId,
                pendingRestart(
                  request.requestId,
                  previous.launch,
                  previousFrontend,
                  "retiring",
                ),
              );
            },
          });
          requireLifecycleAuthority(authority);
          await requireAdmittedFrontendReady("restart activation", authority);
          const activation = await activateOwnedAppCandidate(replacement);
          if (activation.kind === "cancelled") return;
          requireLifecycleAuthority(authority);
          await requireAdmittedFrontendReady("restart commit", authority);
          await requireLaunchActive(
            replacement,
            "restart candidate",
            authority,
          );
          const nextDescriptor = descriptorValue({
            state: "ready",
            launch: replacement.launch,
            frontend: session.frontendRecord?.launch ?? null,
            activation: session.published.activation,
          });
          commitDescriptor(nextDescriptor, {
            authority,
            publishedRecords: [replacement],
          });
          session.current = replacement;
          session.candidate = null;
          rememberRestartTransaction(request.requestId, {
            schemaVersion: DEV_LAUNCH_SUPERVISOR_SCHEMA_VERSION,
            protocolVersion: DEV_LAUNCH_SUPERVISOR_PROTOCOL_VERSION,
            type: "restart_receipt",
            requestId: request.requestId,
            worktreeRoot,
            channel,
            supervisor,
            previousLaunch: previous.launch,
            launch: replacement.launch,
            ...(previousFrontend ? { previousFrontend } : {}),
            ...(session.frontendRecord?.launch
              ? { frontend: session.frontendRecord.launch }
              : {}),
            restartedAtMs: Date.now(),
          });
          const terminalObserved = waitForTerminalObservation(
            request.requestId,
          );
          replacement.exitPromise.then(async (outcome) => {
            await terminalObserved;
            const transition = session.activeTransition;
            if (transition) await transition.transaction;
            if (
              !replacement.restarting &&
              session.current === replacement &&
              !session.stopping
            ) {
              const observation = observeLifecycle(
                "replacement_launch_exit",
              );
              finishFromLaunchExit(replacement, outcome, observation);
            }
          });
        } catch (error) {
          let failure = error;
          let replacementRetired = replacement === null;
          if (replacement && session.current !== replacement) {
            try {
              await retireOwnedLaunch(replacement);
              replacementRetired = true;
              if (session.candidate === replacement) session.candidate = null;
            } catch (cleanupError) {
              failure = new Error(
                `${error.message}; replacement cleanup failed: ${cleanupError.message}`,
              );
              if (!candidatePublished && replacement.launch) {
                try {
                  publishAppCandidate(
                    replacement,
                    previous.launch,
                    authority,
                  );
                  candidatePublished = true;
                } catch (publicationError) {
                  failure = new Error(
                    `${failure.message}; cleanup obligation publication failed: ${publicationError.message}`,
                  );
                }
              }
              failure.mustStop = true;
            }
          }
          if (session.stopping) return;
          const predecessorEndedBeforeRetirement =
            !destructiveBoundaryCrossed && !session.stopping && previous.exited;
          if (
            candidatePublished &&
            replacementRetired &&
            !destructiveBoundaryCrossed &&
            !session.stopping &&
            !predecessorEndedBeforeRetirement
          ) {
            try {
              const restored = descriptorValue({
                state: "ready",
                launch: previous.launch,
                frontend: session.frontendRecord?.launch ?? null,
                activation: session.published.activation,
              });
              commitDescriptor(restored, { authority });
            } catch (publicationError) {
              failure = new Error(
                `${failure.message}; predecessor authority restoration failed: ${publicationError.message}`,
              );
            }
          }
          rememberRestartTransaction(request.requestId, {
            schemaVersion: DEV_LAUNCH_SUPERVISOR_SCHEMA_VERSION,
            protocolVersion: DEV_LAUNCH_SUPERVISOR_PROTOCOL_VERSION,
            type: "restart_rejected",
            requestId: request.requestId,
            previousLaunch: previous.launch,
            ...(previousFrontend ? { previousFrontend } : {}),
            reason: `dev launch restart failed: ${failure.message}`,
            destructiveBoundaryCrossed,
          });
          const mustStop = failure.mustStop === true;
          const terminalObserved =
            destructiveBoundaryCrossed ||
            predecessorEndedBeforeRetirement ||
            mustStop
              ? waitForTerminalObservation(request.requestId)
              : null;
          if (destructiveBoundaryCrossed || mustStop) {
            if (mustStop) session.retainPublishedRecordsOnExit = true;
            enterStopping();
            await terminalObserved;
            session.finish({
              code: 1,
              signal: null,
              ...(mustStop ? { error: failure } : {}),
            });
          } else {
            if (predecessorEndedBeforeRetirement) {
              await terminalObserved;
              if (!session.stopping) session.finish(previous.exit);
            }
          }
        }
      });
    });
  });

  const closeControlEndpoint = () => {
    if (session.controlEndpointClose) return session.controlEndpointClose;
    const closing = (() => {
      const closed = server.listening
        ? waitForServerClose(server)
        : Promise.resolve();
      for (const connection of controlConnections) connection.destroy();
      return closed;
    })();
    session.controlEndpointClose = closing;
    closing.then(
      () => {
        if (session.controlEndpointClose === closing) session.controlEndpointClose = undefined;
      },
      () => {
        if (session.controlEndpointClose === closing) session.controlEndpointClose = undefined;
      },
    );
    return closing;
  };
  return { server, closeControlEndpoint };
}
