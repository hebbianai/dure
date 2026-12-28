import { formatAgentRun } from "./agent-run.mjs";
import { completedRuntimeSession } from "./agent-spawn-query.mjs";
import { checkRemoteInbox } from "./tracked-message.mjs";
import { runReceiptSummary } from "./run-presentation.mjs";
import { withReceiptStartWait } from "./start-wait.mjs";

/** What Dure added to a cloud agent's first message, from its conversation;
 * null when that can't be read now. The Run started either way. */
async function cloudAnswer({ receipt }, backend) {
  const { request, agentId } = receipt?.plan ?? {};
  if (receipt?.state !== "succeeded" || request?.worktree?.kind !== "cloud" || !["codex", "claude"].includes(request.providerId)) return;
  let pushRequest = null;
  try {
    const { collectBackendAgentTranscript } = await import("./agent-transcript-command.mjs");
    const { cloud } = await collectBackendAgentTranscript({ agentId, backend, deadlineMs: 5_000, entryLimit: 1 });
    pushRequest = cloud?.pushRequest ?? null;
  } catch {
    // Reported as null below.
  }
  return { provider: request.providerId, pushRequest };
}

/** What `dure run` prints for a Run that has a runtime: its receipt, with what
 * its start waits on, and how its pane or its registration in the app went. */
export async function runAnswer(report, { presentation, registration, json, ...watch }) {
  const watched = await withReceiptStartWait(report, watch);
  const cloud = await cloudAnswer(watched, watch.backend);
  const inbox = watched.receipt?.state === "succeeded" && !watched.startWait
    ? await checkRemoteInbox(watch.backend, completedRuntimeSession(watched.receipt.completed), watch.requestContext)
    : undefined;
  if (!json) {
    const note = inbox ?? cloud?.pushRequest;
    const added = note ? `${note.message}\n` : "";
    return `${formatAgentRun(watched, { presentation, registration })}\n${added}`;
  }
  const summary = runReceiptSummary(watched, presentation);
  // The summary leads the receipt so agentId/sessionId/panelId/state are the
  // first keys an agent reads; every existing key keeps its name and place.
  return `${JSON.stringify({
    summary: { ...summary, ...(cloud ? { cloud: { ...summary.cloud, ...cloud } } : {}) },
    ...watched,
    ...(inbox ? { hostWarnings: [...(watched.hostWarnings ?? []), inbox] } : {}),
    presentation,
    ...(registration ? { registration } : {}),
  })}\n`;
}
