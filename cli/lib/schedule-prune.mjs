import { backendRequestFailure } from "./backend-request-failure.mjs";
import { performBackendProfileRequest } from "./backend-transport.mjs";
import { isScheduleRuntimeIdle, scheduleRuntimeStatus, SCHEDULE_CLEANUP_CAPABILITY, SCHEDULE_RUNTIME_CAPABILITY } from "./contracts/schedule-runtime.mjs";
import { formatAgentRemovalReport } from "./agent-remove-command.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { listRunRecords } from "./run-agent-selection.mjs";
import { collectScheduleCommand, errorReport, OCCURRENCE_LIMIT_NOTICE, occurrenceStatus } from "./schedule-client.mjs";

/** The Agent ID a schedule occurrence launched, from its Run record. */
async function occurrenceAgentId({ backend, requestBackend, operationId }) {
  const listed = await listRunRecords({ backend, requestBackend, selector: operationId });
  if (listed.error) return { error: listed.error };
  const run = listed.page.runs.find((entry) => entry.operationId === operationId);
  return run ? { agentId: run.agentId }
    : { error: { code: "run_not_found", message: `No Run record on backend ${backend.profile.id} matches ${operationId}.` } };
}

const reasons = {
  manual: "started by hand",
  prompt: "messages to an existing agent",
  pending: "pending start",
  failed: "failed to start",
  removed: "already removed",
  working: "still working",
  input: "written to after launch",
  manager: "manages other agents",
  goal: "has an open goal",
  messages: "has unread messages",
  decision: "waiting for a decision",
  awake: "kept awake",
  renamed: "renamed",
  history: "restarted, moved or can't be checked",
  worktree: "worktree has uncommitted or untracked changes, commits outside the default branch, or could not be verified",
  unreadable: "agent state unreadable",
  asleep: "asleep without a report",
};

function protection({ agentId, launchState, cleanup }, status) {
  if (agentId) return "prompt";
  if (launchState !== "started") return launchState;
  if (cleanup?.reason) return Object.hasOwn(reasons, cleanup.reason) ? cleanup.reason : "unreadable";
  if (!cleanup?.revision || !status || status === "runtimeUnavailable") return "unreadable";
  return null;
}

export async function collectSchedulePrune({
  scheduleId, apply = false, backend, deadlineMs, removeAgent, requestBackend = performBackendProfileRequest,
}) {
  const profile = backend?.profile;
  if (profile && !backend.error && !profile.expected?.capabilities?.includes(SCHEDULE_RUNTIME_CAPABILITY)) {
    return errorReport("prune", "schedule_prune_runtime_unavailable", Date.now(), 0, { profileId: profile.id,
      message: `Backend ${profile.id} does not report the runtime of scheduled Runs, so idle Runs cannot be ` +
        "told apart. Update the backend, or remove each Run with dure remove." });
  }
  // Older backends only observe unreported Runs and resolve the Agent ID on apply.
  const guarded = profile?.expected?.capabilities?.includes(SCHEDULE_CLEANUP_CAPABILITY);
  const options = { scheduleId, backend, deadlineMs: deadlineMs ?? (guarded ? 10_000 : undefined), requestBackend };
  const read = await collectScheduleCommand({ ...options, action: "occurrences", cleanup: guarded });
  if (read.error) return { ...read, action: "prune" };
  const { occurrences, ...base } = read;
  const messages = occurrences.length > 0 && occurrences.every(item => item.agentId !== undefined);
  const runs = [];
  const skipped = {};
  let timedOut = 0;
  const leftAlone = [];
  for (const item of occurrences) {
    const { idempotencyKey, operationId, runtime, cleanup } = item;
    const started = item.launchState === "started" && runtime && item.agentId === undefined;
    if (!guarded && !started) continue;
    const runtimeStatus = scheduleRuntimeStatus(runtime);
    const finished = item.run?.completed || (guarded && runtimeStatus === "asleep" && !item.blockedReason && cleanup?.revision);
    const row = { idempotencyKey, operationId, runtimeStatus, status: finished ? "Finished" : occurrenceStatus(item) };
    if (guarded) Object.assign(row, { agentId: cleanup?.agentId ?? item.agentId, name: cleanup?.name,
      scheduledForMs: item.trigger.scheduledForMs, blockedReason: item.blockedReason });
    const idle = isScheduleRuntimeIdle(runtime);
    const reason = guarded ? protection(item, runtimeStatus) : !idle;
    if (reason) {
      const timeout = runtime?.errorCode === "schedule_runtime_observation_timeout";
      if (started && !item.run?.completed && !idle && runtimeStatus !== "stopped") {
        skipped[runtimeStatus] = (skipped[runtimeStatus] ?? 0) + 1;
        if (!guarded && timeout) timedOut++;
      }
      if (guarded) {
        const retry = reason === "unreadable" && (timeout || cleanup?.reason === "busy");
        const message = reasons[reason] + (retry ? ", run again to include it" : "");
        leftAlone.push({ ...row, reason, message });
      }
      continue;
    }
    if (guarded && runtime.state === "observed") row.warning = "Dure can't tell whether someone typed in this terminal.";
    if (apply) {
      try {
        if (guarded) {
          row.stop = await removeAgent(row.agentId, backend, { operationId, revision: cleanup.revision });
        } else {
          const agent = await occurrenceAgentId({ backend, requestBackend, operationId });
          row.stop = agent.error ? { apiVersion: "dure.agent-stop/v1", ok: false, error: agent.error }
            : await removeAgent(agent.agentId, backend);
        }
      } catch (error) {
        row.stop = { apiVersion: "dure.agent-stop/v1", ok: false, error: backendRequestFailure(error, profile) };
      }
    }
    runs.push(row);
  }
  return { ...base, kind: "dure.schedules.prune", action: "prune",
    scheduleId, applied: apply, runs, skipped, ...(guarded ? { messages, leftAlone } : {}), ...(timedOut ? { timedOut } : {}) };
}

export function schedulePruneExitCode(report) {
  if (report.kind === "dure.schedules.error") return 2;
  return report.runs.every((run) => !run.stop || run.stop.ok) ? 0 : 1;
}

const SKIPPED_LABELS = {
  providerWorking: (count) => `${count} working`,
  asleep: (count) => `${count} asleep after idle`,
  runtimeUnavailable(count, timedOut = 0) {
    const groups = [];
    if (count > timedOut) groups.push(`${count - timedOut} agent state unreadable`);
    if (timedOut) groups.push(`${timedOut} with no runtime status; run again to include ${timedOut === 1 ? "it" : "them"}`);
    return groups.join(", ");
  },
};

const plural = (count, noun) => `${count} ${noun}${count === 1 ? "" : "s"}`;

export function formatSchedulePrune(report) {
  if (report.kind === "dure.schedules.error") {
    return `Dure schedule prune unavailable: ${report.error.remoteCode ?? report.error.code}` +
      (report.error.message ? `\n${report.error.message}` : "");
  }
  const { scheduleId, runs, applied } = report;
  if (report.messages) return `Schedule ${scheduleId} sends messages to an existing agent. Nothing to prune.`;
  const stopped = runs.filter((run) => run.stop?.ok).length;
  const lines = [runs.length === 0
    ? `Schedule ${scheduleId}: no idle Runs to stop.`
    : applied
      ? `Schedule ${scheduleId}: stopped ${stopped} of ${plural(runs.length, "idle Run")}; workspaces are kept.`
      : `Schedule ${scheduleId}: ${plural(runs.length, "idle Run")} would be stopped; workspaces are kept.`];
  if (runs.length > 0) {
    const columns = report.leftAlone ? "AGENT\tRUN TIME\t" + (applied ? "STATUS\t" : "") : "";
    lines.push(`RUN KEY\t${columns}${applied ? "RESULT" : "STATUS"}`);
    for (const run of runs) {
      const agent = run.name ? `${run.name} (${run.agentId})\t${new Date(run.scheduledForMs).toISOString()}\t` : "";
      const status = applied && !report.leftAlone ? "" : run.status + (applied ? "\t" : "");
      const result = applied ? formatAgentRemovalReport(run.stop, run.name ?? run.operationId) : run.warning ? " — " + run.warning : "";
      lines.push(`${run.idempotencyKey}\t${agent}${status}${result}`);
    }
  }
  const skipped = Object.entries(report.skipped).map(([status, count]) => SKIPPED_LABELS[status]?.(count, report.timedOut) ??
    `${count} ${status}`);
  if (report.leftAlone) {
    const groups = new Map();
    for (const row of report.leftAlone) {
      if (!groups.has(row.message)) groups.set(row.message, { reason: row.reason, names: [] });
      groups.get(row.message).names.push(row.name ?? row.agentId ?? row.idempotencyKey);
    }
    for (const [message, { reason, names }] of groups) {
      const detail = reason === "removed" || reason === "failed" ? "" : ` (${names.join(", ")})`;
      lines.push(`Left alone: ${names.length} ${message}${detail}`);
    }
  } else if (skipped.length > 0) lines.push(`Left alone: ${skipped.join(", ")}.`);
  if (!report.complete) lines.push(OCCURRENCE_LIMIT_NOTICE);
  if (!applied && runs.length > 0) {
    lines.push(`Stop them: ${dureCommandLine(["schedule", "prune", scheduleId, "--backend", report.source.profileId, "--yes"])}`);
  }
  return lines.join("\n");
}
