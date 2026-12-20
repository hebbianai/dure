// How far a Run's launch got. A Run record lists only the launch state; its
// spawn receipt holds the stage and the error.
import { collectAgentSpawnQuery, plannedStages } from "./agent-spawn-query.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { runReceiptSummary } from "./run-presentation.mjs";

/** As long as the runtime read beside it: over SSH each request dials anew. */
const RECEIPT_DEADLINE_MS = 45_000;

/** The report of a recorded Run's receipt, whose `receipt` is missing when it
 * could not be read. */
export function readRunReceipt({ run, backend, requestBackend }) {
  return collectAgentSpawnQuery({ action: "status", operationId: run.operationId, backend, requestBackend,
    deadlineMs: RECEIPT_DEADLINE_MS });
}

/**
 * What `dure runs show` says about a Run that has not launched, as `launch`:
 * its `state`, the `stage` it is at, and the `error` (`code`, `detail`) that
 * stopped it, if any. A receipt that could not be read (`launchError`) costs
 * only the last two. Nothing for a Run that launched. Read it before the
 * Agent's runtime, or a launch that finishes in between reads as having none.
 */
export async function collectRunLaunch({ run, backend, requestBackend }) {
  if (run.launchState === "succeeded") return {};
  const report = await readRunReceipt({ run, backend, requestBackend });
  const { receipt } = report;
  if (!receipt) {
    return { launch: { state: run.launchState }, launchError: report.error ?? { code: "run_receipt_unavailable" } };
  }
  if (receipt.state === "succeeded") return {};
  // Only facts: what `dure run` advises names a command that a schedule or a
  // workflow, which start Runs too, never ran.
  const { error } = runReceiptSummary(report);
  return { launch: { state: receipt.state, stage: plannedStages(receipt.plan)[receipt.completed.length] ?? null,
    error: error && { code: error.code, detail: error.detail } } };
}

/** Run launch states whose launch goes on by itself, and those that stopped
 * short of a known end. */
const LAUNCHING = new Set(["applying", "ready_to_succeed"]);
const LAUNCH_STOPPED = new Set(["inspect_before_retry", "retry_required", "failed", "manual_intervention_required"]);

/**
 * Why a switch or resume finds no runtime recorded for `agentId` on backend
 * `backendId`, also when it read again (runtimeToActOn), with the one step
 * that helps, by how far the launch of its Run (`run`, the record) got: a
 * launch still under way records one by itself; one that stopped says why in
 * dure runs show; after one that finished, or with no Run, the Agent may run
 * on another backend. It is never a reason to stop, start or switch anything.
 */
export function noRuntimeReason({ run, agentId, backendId }) {
  const none = `Backend ${backendId} has no runtime recorded for ${agentId}, also when read again, ` +
    "so nothing was stopped, started or switched.";
  const show = dureCommandLine(["runs", "show", agentId, "--backend", backendId]);
  if (LAUNCHING.has(run?.launchState)) {
    return `${none} Its launch has not recorded one yet and goes on by itself; try again once ${show} names its runtime.`;
  }
  if (LAUNCH_STOPPED.has(run?.launchState)) {
    return `${none} Its launch stopped (${run.launchState}) before it recorded one; ${show} names the stage and the error.`;
  }
  return `${none} ${run ? "Its launch finished, so it" : "It has no Run record either, so it"} may run on another ` +
    "backend: select that one with --backend.";
}

/** The lines `dure runs show` prints for collectRunLaunch's facts, if any. */
export function formatRunLaunch({ launch, launchError }) {
  if (!launch) return [];
  if (launchError) {
    return [`Launch: ${launch.state}; its stage and error could not be read now (${launchError.remoteCode ?? launchError.code})`];
  }
  const { state, stage, error } = launch;
  return [
    `Launch: ${state}${stage ? ` at ${stage}` : ""}`,
    ...(error ? [`Error: ${error.code}`] : []),
    ...(error?.detail ? [`Detail: ${error.detail}`] : []),
  ];
}
