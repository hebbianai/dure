// What an agent that a command just started waits on, before that command says
// that it started.
import { agentRuntimeTerminalSession } from "./contracts/agent-runtime.mjs";
import { inspectAgentRuntime } from "./run-agent-selection.mjs";
import { gateGuidance } from "./run-startup-gate.mjs";
import { collectSessionQuery } from "./session-query.mjs";
import { sessionAgentState } from "./session-runtime-projection.mjs";

/** Providers whose Host says that they started, or that a person is needed. Any
 * other may say nothing until its first turn, so its silence tells nothing. */
const REPORT_THEIR_START = new Set(["claude"]);

/** A Host raises a silent start 30 s after its agent started (Hmux's
 * `UNNAMED_OBSTACLE_GRACE`); the rest covers the start of its process and the
 * Host's next look. */
const START_WATCH_MS = 45_000;
const LOOK_MS = 1_000;
/** A provider may report its start before it draws a first-run question, which
 * its Host raises 8 s after the start (Hmux's `NAMED_OBSTACLE_GRACE`). Only the
 * program's own status says earlier that nothing follows. */
const REPORT_SETTLE_MS = 10_000;

/** What a start needs a person for, by its Host's state: the gate it names
 * (`login`, `code_mode`), `approval`, or `terminal` where nobody can name it.
 * Null once the agent started or ended, and undefined while its Host has seen
 * neither. A dialog the program reports open is not past its start, and its Host
 * raises it a few seconds later. */
export function startWait(state) {
  if (!state || state.lifecycle === "starting") return undefined;
  if (state.lifecycle === "exited") return null;
  if (state.startupGate) return state.startupGate;
  if (state.attention === "approval_required") return "approval";
  if (state.attention === "input_required") return "terminal";
  const program = state.programStatus?.state;
  return state.attention === "error" || (program && program !== "blocked") ? null : undefined;
}

/** Watches the Agent's start on its Host. What it waits on, as startWait names
 * it, with the Session that shows it; null when it started, when nothing says
 * `within` its time and when it can't be read. The start was made either way. */
export async function watchStart({ agentId, providerId, backend, requestBackend, hmuxCommand, collect = collectSessionQuery, within = START_WATCH_MS,
  now = Date.now, pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms)) }) {
  if (!REPORT_THEIR_START.has(providerId)) return null;
  const began = now();
  const deadline = began + Math.min(within, START_WATCH_MS);
  try {
    const { observation } = await inspectAgentRuntime({ backend, requestBackend }, agentId);
    const target = agentRuntimeTerminalSession(observation);
    if (!target) return null;
    for (;;) {
      const { session } = await collect({ action: "show", ...target, backend, requestBackend, ...(hmuxCommand ? { hmuxCommand } : {}) });
      if (!session) return null;
      const state = sessionAgentState(session);
      const on = startWait(state);
      if (on !== undefined) return on && { on, agentId, ...target };
      const settled = state?.source === "provider_event" && !state.programStatus && now() - began >= REPORT_SETTLE_MS;
      if (settled || now() + LOOK_MS > deadline) return null;
      await pause(LOOK_MS);
    }
  } catch {
    return null;
  }
}

/** `report`, a Run's or spawn's, with what its agent's start waits on where its
 * receipt can't say: the agent started without a brief, or the backend stopped
 * waiting before the Host named what holds the brief. A delivered brief was
 * read, and a receipt that names a gate says it already. */
export async function withReceiptStartWait(report, watch, watchOne = watchStart) {
  const { receipt } = report;
  const unsaid = receipt?.state === "succeeded" ? !receipt.completed?.some(({ stage }) => stage === "prompt_delivery")
    : receipt?.recovery?.error_code === "agent_spawn_prompt_held";
  const startWait = unsaid
    ? await watchOne({ agentId: receipt.plan.agentId, providerId: receipt.plan.request.providerId, ...watch }) : null;
  return startWait ? { ...report, startWait } : report;
}

/** What to say of a start that waits, after the lines that say it was made. */
export const startWaitLines = (wait, backendProfileId) => (wait
  ? [`It runs, but it is not working yet. ${gateGuidance({ ...wait, gate: wait.on, backendProfileId })}`,
    "It reads nothing before that. dure send refuses until then."] : []);
