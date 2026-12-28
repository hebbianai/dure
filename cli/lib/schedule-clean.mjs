import { formatAgentRemovalReport } from "./agent-remove-command.mjs";
import { backendCapabilityUnsupported, backendRequestFailure } from "./backend-request-failure.mjs";
import { scheduleRuntimeStatus, SCHEDULE_CLEANUP_CAPABILITY } from "./contracts/schedule-runtime.mjs";
import { collectScheduleCommand, errorReport, MAX_SCHEDULE_OCCURRENCES, occurrenceStatus } from "./schedule-client.mjs";

const reasons = {
  manual: "started by hand",
  prompt: "messages to an existing agent",
  pending: "pending start",
  failed: "failed to start",
  removed: "already removed",
  working: "still working",
  input: "written to after launch",
  manager: "manages other agents",
  history: "complete input history unavailable",
  worktree: "worktree has uncommitted or untracked changes, commits outside the default branch, or could not be verified",
  unreadable: "agent state unreadable",
  waiting: "no blockage or report yet",
};

function leaveAlone(item) {
  if (item.agentId) return "prompt";
  if (item.trigger.kind !== "scheduled") return "manual";
  if (item.launchState !== "started") return item.launchState;
  const { cleanup, runtime } = item;
  if (cleanup?.reason) return Object.hasOwn(reasons, cleanup.reason) ? cleanup.reason : "unreadable";
  const status = scheduleRuntimeStatus(runtime);
  if (!cleanup?.revision || !status || status === "runtimeUnavailable") return "unreadable";
  if (status === "providerWorking" || status === "providerStarting") return "working";
  if (item.run?.completed || item.blockedReason || item.run?.blockedBy ||
    ["inputRequired", "approvalRequired", "signedOut", "providerError", "turnFailed", "exitedWithoutReport"].includes(status)) return;
  return "waiting";
}

export async function collectScheduleClean({ scheduleId, backend, deadlineMs = 10_000, requestBackend, removeAgent, apply = false }) {
  const options = { scheduleId, backend, deadlineMs, requestBackend };
  const unsupported = backendCapabilityUnsupported(backend, SCHEDULE_CLEANUP_CAPABILITY, "check whether scheduled agents can be removed");
  if (backend?.profile && !backend.error && unsupported) {
    return errorReport("clean", unsupported.code, Date.now(), 0, unsupported);
  }
  const shown = await collectScheduleCommand({ ...options, action: "show" });
  if (shown.error) return { ...shown, action: "clean" };
  const messages = Boolean(shown.schedule.agentPrompt);
  const read = messages ? shown : await collectScheduleCommand({ ...options, action: "occurrences", cleanup: true });
  if (read.error) return { ...read, action: "clean" };
  const { occurrences = [], schedule, ...base } = read;
  const runs = [];
  const skipped = [];
  for (const item of occurrences) {
    const { idempotencyKey, operationId, cleanup } = item;
    const row = { idempotencyKey, operationId, agentId: cleanup?.agentId, name: cleanup?.name,
      scheduledForMs: item.trigger.scheduledForMs, blockedReason: item.blockedReason,
      status: item.run?.completed ? "Finished" : occurrenceStatus(item) };
    const reason = leaveAlone(item);
    if (reason) {
      skipped.push({ ...row, reason, message: reasons[reason] });
      continue;
    }
    if (apply) {
      try {
        row.stop = await removeAgent(row.agentId, backend, { operationId, revision: cleanup.revision });
      } catch (error) {
        row.stop = { ok: false, error: backendRequestFailure(error, backend.profile) };
      }
    }
    runs.push(row);
  }
  return { ...base, kind: "dure.schedules.clean", action: "clean", scheduleId, messages, applied: apply,
    complete: occurrences.length < MAX_SCHEDULE_OCCURRENCES, runs, skipped };
}

export function scheduleCleanExitCode(report) {
  if (report.error) return 2;
  return report.applied && report.runs.some(row => !row.stop?.ok) ? 1 : 0;
}

export function formatScheduleClean(report) {
  if (report.error) return [report.error.remoteCode ?? report.error.code, report.error.message].filter(Boolean).join("\n");
  const { scheduleId, applied, runs, skipped } = report;
  if (report.messages) return `Schedule ${scheduleId} sends messages to an existing agent. Nothing to clean.`;
  const lines = [`Schedule ${scheduleId}: ${!runs.length ? "nothing to clean." : applied ? "removal results" : "would remove"}`];
  for (const row of runs) {
    const result = applied ? `\t${formatAgentRemovalReport(row.stop, row.name)}` : "";
    lines.push(`${row.name} (${row.agentId})\t${new Date(row.scheduledForMs).toISOString()}\t${row.status}${result}`);
  }
  for (const [reason, group] of Map.groupBy(skipped, row => row.reason)) {
    const names = group.map(row => row.name ?? row.idempotencyKey);
    lines.push(`Left alone: ${group.length} ${reasons[reason]} (${names.join(", ")})`);
  }
  if (!report.complete) lines.push(`Only the newest ${MAX_SCHEDULE_OCCURRENCES} runs were checked.`);
  return lines.join("\n");
}
