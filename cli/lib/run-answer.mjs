import { formatAgentRun } from "./agent-run.mjs";
import { runReceiptSummary } from "./run-presentation.mjs";
import { withReceiptStartWait } from "./start-wait.mjs";

/** What `dure run` prints for a Run that has a runtime: its receipt, with what
 * its start waits on, and how its pane or its registration in the app went. */
export async function runAnswer(report, { presentation, registration, json, ...watch }) {
  const watched = await withReceiptStartWait(report, watch);
  if (!json) return `${formatAgentRun(watched, { presentation, registration })}\n`;
  // The summary leads the receipt so agentId/sessionId/panelId/state are the
  // first keys an agent reads; every existing key keeps its name and place.
  return `${JSON.stringify({
    summary: runReceiptSummary(watched, presentation),
    ...watched,
    presentation,
    ...(registration ? { registration } : {}),
  })}\n`;
}
