import { backendRequestFailure } from "./backend-request-failure.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { isScheduleRuntimeIdle, scheduleRuntimeStatus, SCHEDULE_RUNTIME_CAPABILITY } from "./contracts/schedule-runtime.mjs";
import { formatAgentRemovalReport } from "./agent-remove-command.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { listRunRecords } from "./run-agent-selection.mjs";
import { collectScheduleCommand, errorReport, MAX_SCHEDULE_OCCURRENCES, occurrenceStatus } from "./schedule-client.mjs";

/** The Agent ID a schedule occurrence launched, from its Run record. */
async function occurrenceAgentId({ backend, requestBackend, operationId }) {
  try {
    const listed = await listRunRecords({ backend, requestBackend, selector: operationId });
    if (listed.error) return { error: listed.error };
    const run = listed.page.runs.find((entry) => entry.operationId === operationId);
    return run ? { agentId: run.agentId }
      : { error: { code: "run_not_found", message: `No Run record on backend ${backend.profile.id} matches ${operationId}.` } };
  } catch (error) {
    return { error: backendRequestFailure(error, backend.profile) };
  }
}

/**
 * Stops the idle Runs one schedule launched: Runs that hold a runtime but run
 * no turn (see isScheduleRuntimeIdle). Without `apply` it only lists them.
 * Each Run is removed through `removeAgent`, the path `dure remove` takes, so its
 * workspace is kept. A working, sleeping or unobserved Run is left alone and
 * counted by status; a stopped one has nothing left to stop.
 */
export async function collectSchedulePrune({
  scheduleId, apply = false, backend, deadlineMs, removeAgent, requestBackend = performBackendProfileRequest,
}) {
  const profile = backend?.profile;
  if (profile && !backend.error && !profile.expected?.capabilities?.includes(SCHEDULE_RUNTIME_CAPABILITY)) {
    return errorReport("prune", "schedule_prune_runtime_unavailable", Date.now(), 0, { profileId: profile.id,
      message: `Backend ${profile.id} does not report the runtime of scheduled Runs, so idle Runs cannot be ` +
        "told apart. Update the backend, or remove each Run with dure remove." });
  }
  const read = await collectScheduleCommand({ action: "occurrences", scheduleId, backend, deadlineMs, requestBackend });
  if (read.kind === "dure.schedules.error") return { ...read, action: "prune" };
  const { occurrences, ...base } = read;
  const runs = [];
  const skipped = {};
  // Only a started Run that has not reported carries a runtime observation.
  // A prompt for an agent that exists started none: its agent is not the
  // schedule's to remove.
  const started = (item) => item.launchState === "started" && item.runtime && item.agentId === undefined;
  for (const occurrence of occurrences.filter(started)) {
    const runtimeStatus = scheduleRuntimeStatus(occurrence.runtime);
    if (isScheduleRuntimeIdle(occurrence.runtime)) {
      runs.push({ idempotencyKey: occurrence.idempotencyKey, operationId: occurrence.operationId, runtimeStatus,
        status: occurrenceStatus(occurrence) });
    } else if (runtimeStatus !== "stopped") {
      skipped[runtimeStatus] = (skipped[runtimeStatus] ?? 0) + 1;
    }
  }
  if (apply) {
    for (const run of runs) {
      const agent = await occurrenceAgentId({ backend, requestBackend, operationId: run.operationId });
      run.stop = agent.error ? { apiVersion: "dure.agent-stop/v1", ok: false, error: agent.error }
        : await removeAgent(agent.agentId, backend);
    }
  }
  return { ...base, kind: "dure.schedules.prune", action: "prune", complete: occurrences.length < MAX_SCHEDULE_OCCURRENCES,
    scheduleId, applied: apply, runs, skipped };
}

export function schedulePruneExitCode(report) {
  if (report.kind === "dure.schedules.error") return 2;
  return report.runs.every((run) => !run.stop || run.stop.ok) ? 0 : 1;
}

const SKIPPED_LABELS = {
  providerWorking: (count) => `${count} working`,
  asleep: (count) => `${count} asleep after idle`,
  runtimeUnavailable: (count) => `${count} with no runtime status; run again to include ${count === 1 ? "it" : "them"}`,
};

const plural = (count, noun) => `${count} ${noun}${count === 1 ? "" : "s"}`;

export function formatSchedulePrune(report) {
  if (report.kind === "dure.schedules.error") {
    return `Dure schedule prune unavailable: ${report.error.remoteCode ?? report.error.code}` +
      (report.error.message ? `\n${report.error.message}` : "");
  }
  const { scheduleId, runs, applied } = report;
  const stopped = runs.filter((run) => run.stop?.ok).length;
  const lines = [runs.length === 0
    ? `Schedule ${scheduleId}: no idle Runs to stop.`
    : applied
      ? `Schedule ${scheduleId}: stopped ${stopped} of ${plural(runs.length, "idle Run")}; workspaces are kept.`
      : `Schedule ${scheduleId}: ${plural(runs.length, "idle Run")} would be stopped; workspaces are kept.`];
  if (runs.length > 0) {
    lines.push(applied ? "RUN KEY\tRESULT" : "RUN KEY\tSTATUS");
    for (const run of runs) {
      lines.push(`${run.idempotencyKey}\t${applied ? formatAgentRemovalReport(run.stop, run.operationId) : run.status}`);
    }
  }
  const skipped = Object.entries(report.skipped).map(([status, count]) => SKIPPED_LABELS[status]?.(count) ??
    `${count} ${status}`);
  if (skipped.length > 0) lines.push(`Left alone: ${skipped.join(", ")}.`);
  if (!report.complete) lines.push(`Read the newest ${MAX_SCHEDULE_OCCURRENCES} occurrences only; older Runs are not included.`);
  if (!applied && runs.length > 0) {
    lines.push(`Stop them: ${dureCommandLine(["schedule", "prune", scheduleId, "--backend", report.source.profileId, "--yes"])}`);
  }
  return lines.join("\n");
}
