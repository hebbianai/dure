// How far a Run's launch got. A Run record lists only the launch state; its
// spawn receipt holds the stage and the error.
import { collectAgentSpawnQuery, plannedStages } from "./agent-spawn-query.mjs";
import { CONVERSATION_FORK_CAPABILITY } from "./contracts/agent-spawn-fork.mjs";
import { canResumeCloud } from "./contracts/agent-spawn-worktree.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { unfinishedLaunch } from "./run-children.mjs";
import { ageAgo } from "./phrases.mjs";
import { askingFirstPrompt, firstPromptLines } from "./run-first-prompt.mjs";
import { runReceiptSummary } from "./run-presentation.mjs";
import { folderTrustStanding } from "./run-startup-gate.mjs";

/** As long as the runtime read beside it: over SSH each request dials anew. */
const RECEIPT_DEADLINE_MS = 45_000;

/** The report of a recorded Run's receipt, whose `receipt` is missing when it
 * could not be read. */
export function readRunReceipt({ run, backend, requestBackend }) {
  return collectAgentSpawnQuery({ action: "status", operationId: run.operationId, backend, requestBackend,
    deadlineMs: RECEIPT_DEADLINE_MS });
}

const CLOUD_KEEPS_PERMISSION_MODE = "A cloud agent keeps the permission mode it started with. Nothing was restarted.";

export const CLOUD_NOT_RESUMABLE = "This cloud agent can't be restarted. You can still read its conversation.";

/** The Run list has no execution place. Only read the original plan where
 * knowing the place could change the advice, never infer it from a login.
 * A running Agent without a thread may still get one, unless this stops it.
 * No cloud Agent restarts in another permission mode (`changesPermission`). */
export async function cloudResumeRefusal({ run, backend, requestBackend }, observation,
  { stopping = false, changesPermission = false } = {}) {
  if (!run?.operationId) return;
  const authority = observation?.receipt?.authority;
  const missingThread = observation?.state === "closed"
    ? observation.source?.interactionProfile === "structured_protocol" && !observation.providerConversationRef
    : stopping && authority?.interactionProfile === "structured_protocol" && !authority.binding.providerConversationRef;
  if (!changesPermission && run.providerId !== "antigravity" && !(canResumeCloud(run.providerId) && missingThread)) return;
  const { receipt } = await readRunReceipt({ run, backend, requestBackend });
  if (receipt?.plan.agentId === run.agentId && receipt.plan.request.worktree.kind === "cloud") {
    return { code: "cloud_not_resumable", message: changesPermission ? CLOUD_KEEPS_PERMISSION_MODE : CLOUD_NOT_RESUMABLE };
  }
}

/**
 * What `dure runs show` says about a Run that has not launched, as `launch`:
 * its `state`, the `stage` it is at, and the `error` (`code`, `detail`) that
 * stopped it, if any, with a `message` where the person's answer about its
 * folder decides how it goes on, and the `firstPrompt` its Host held for it: what
 * became of that since. A receipt that could not be read (`launchError`) costs
 * all but the first. Nothing for a Run that launched. Read it before the
 * Agent's runtime, or a launch that finishes in between reads as having none.
 */
export async function collectRunLaunch({ run, backend, requestBackend }) {
  if (run.launchState === "succeeded" && !backend.profile.expected?.capabilities?.includes(CONVERSATION_FORK_CAPABILITY)) return {};
  const asking = askingFirstPrompt(requestBackend);
  const report = await readRunReceipt({ run, backend, requestBackend: asking.requestBackend });
  const { receipt } = report;
  if (!receipt) {
    return { launch: { state: run.launchState }, launchError: report.error ?? { code: "run_receipt_unavailable" } };
  }
  const { providerConversationFork } = receipt.plan.request;
  const history = providerConversationFork ? { providerConversationFork } : {};
  if (receipt.state === "succeeded") return history;
  // Only facts: what `dure run` advises names a command that a schedule or a
  // workflow, which start Runs too, never ran.
  const { error } = runReceiptSummary(report);
  const firstPrompt = asking.answer(), settlement = asking.settlement();
  return { ...history, launch: { state: receipt.state, stage: plannedStages(receipt.plan)[receipt.completed.length] ?? null,
    error: error && { code: error.code, detail: error.detail, message: folderTrustStanding(receipt) },
    ...(settlement && { settlement }), ...(firstPrompt && { firstPrompt }) } };
}

/**
 * Why a switch or resume finds no runtime recorded for the Agent of `run` (its
 * Run record) on backend `backendId`, also when it read again
 * (runtimeToActOn), with the one step that helps, by how far its launch got
 * (unfinishedLaunch): a launch still under way records one by itself; one
 * that stopped says why in dure runs show; after one that succeeded, the Agent
 * may run on another backend. It is never a reason to stop, start or switch
 * anything.
 */
export function noRuntimeReason({ run, backendId }) {
  const none = `Backend ${backendId} has no runtime recorded for ${run.agentId}, also when read again, ` +
    "so nothing was stopped, started or switched.";
  const show = dureCommandLine(["runs", "show", run.agentId, "--backend", backendId]);
  const launch = unfinishedLaunch(run);
  if (launch?.state === "launching") {
    return `${none} Its launch has not recorded one yet and goes on by itself; try again once ${show} names its runtime.`;
  }
  return launch
    ? `${none} Its launch stopped (${run.launchState}) before it recorded one; ${show} names the stage and the error.`
    : `${none} Its launch succeeded, so it may run on another backend: select that one with --backend.`;
}

const STARTED_BY = {
  request: "a request from the app, a phone or the CLI",
  account_recovery: "account recovery",
  message: "a message that waited for it",
  schedule: "a schedule",
  update: "Dure, to move it to an updated version",
  unexpected_stop: "Dure, because its process had stopped",
};

/** The line `dure runs show` prints for what last started the Agent, and when.
 * None where its backend recorded no such start, or names a cause that this
 * CLI doesn't know. */
export function formatLastStart(runtime, nowMs) {
  const { cause = "", atMs } = runtime?.projectionContext?.lastStart ?? {};
  const at = new Date(Number.isSafeInteger(atMs) ? atMs : Number.NaN);
  if (!Object.hasOwn(STARTED_BY, cause) || Number.isNaN(at.getTime())) return [];
  return [`Last started: ${ageAgo(nowMs - atMs)} (${at.toISOString()}), by ${STARTED_BY[cause]}`];
}

/** The lines `dure runs show` prints for collectRunLaunch's facts, if any, of
 * the Agent `reference` names. */
export function formatRunLaunch({ launch, launchError, providerConversationFork }, reference) {
  const history = providerConversationFork ? [`Forked from conversation: ${providerConversationFork.sourceConversationRef}`] : [];
  if (!launch) return history;
  if (launchError) {
    return [`Launch: ${launch.state}; its stage and error could not be read now (${launchError.remoteCode ?? launchError.code})`];
  }
  const { state, stage, error, firstPrompt } = launch;
  return [
    ...history,
    `Launch: ${state}${stage ? ` at ${stage}` : ""}`,
    ...(error ? [`Error: ${error.code}`] : []),
    ...(error?.detail ? [`Detail: ${error.detail}`] : []),
    ...(error?.message ? [error.message] : []),
    ...firstPromptLines(firstPrompt, reference, launch.settlement?.state),
  ];
}
