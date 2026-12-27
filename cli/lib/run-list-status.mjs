// Read-only Run observations. Launch receipts never prove current liveness.
import {
  agentRuntimeChatBinding, agentRuntimeRestingSinceMs, agentRuntimeTerminalSession, agentRuntimeWakeTarget, sameAgentRuntimeFence,
} from "./contracts/agent-runtime.mjs";
import { observedProviderExit } from "./contracts/agent-session-exit.mjs";
import { READ, READ_CAPABILITY } from "./chat-input.mjs";
import { requestRecoveryPin } from "./recovery-pin.mjs";
import { supportsFirstPrompt } from "./run-first-prompt.mjs";
import { collectRunLaunch } from "./run-launch.mjs";
import { inspectAgentRuntime } from "./run-agent-selection.mjs";
import { collectFilteredSessionQuery } from "./session-census.mjs";
import { sameGeneration } from "./session-runtime-projection.mjs";

const unknown = { recovery: "unknown", liveness: "unknown" };

/** What a Run's Agent is now, with `restingSinceMs` for one that its backend
 * says rests. Any other that waits to be woken, such as a Chat that ended at
 * its limit, has exited. */
async function livenessNow(scope, agentId, census) {
  const { observation } = await inspectAgentRuntime(scope, agentId);
  if (!observation) return { liveness: "unknown" };
  const restingSinceMs = agentRuntimeRestingSinceMs(observation);
  if (restingSinceMs !== undefined) return { liveness: "resting", restingSinceMs };
  if (agentRuntimeWakeTarget(observation)) return { liveness: "exited" };
  return { liveness: await liveness(scope, agentId, observation, census) };
}

async function liveness(scope, agentId, observation, census) {
  if (observation.state === "closed" && observation.stage === "stopped") return "exited";
  const session = agentRuntimeTerminalSession(observation);
  const chat = agentRuntimeChatBinding(observation);
  const rows = census?.kind === "dure.sessions.list" ? census.sessions : [];
  const observed = rows.find((row) => session
    ? row.sessionId === session.sessionId && row.workspaceId === session.workspaceId
    : chat && row.chatRuntime?.agentId === agentId && row.chatRuntime.interactionSessionId === chat.interactionSessionId);
  if (observed) {
    if (session && (!observed.liveness.exactGeneration ||
        !sameGeneration(observed.runtime.generation, observation.receipt.authority.authority))) return "unknown";
    return observed.liveness.state;
  }
  // A missing/incomplete census, or a row without its Chat binding, cannot
  // prove an exit. A Chat can still report its own committed exit.
  if (chat) {
    const response = await scope.requestBackend(scope.backend.profile, {
      operation: READ, requiredCapabilities: [READ_CAPABILITY],
      body: { schemaVersion: 1, interactionSessionId: chat.interactionSessionId, direction: "tail", cursor: null, limit: 64 },
    }, scope.backend.transportOptions);
    const page = response.result?.read?.type === "page" ? response.result.read.page : null;
    if (page?.binding?.interactionSessionId === chat.interactionSessionId &&
        sameAgentRuntimeFence(page.binding.runtime, chat.runtime) && observedProviderExit(page)) return "exited";
  }
  return "unknown";
}

/** Adds each Run's per-Agent recovery choice and current liveness using
 * the same backend reads as runs recovery, runs show and ls. A failed read
 * stays unknown without hiding the durable Run. */
export async function observeRunStatuses(runs, scope, collect = collectFilteredSessionQuery) {
  if (!runs.length) return runs;
  const census = await collect({ action: "list", ...scope }, () => true).catch(() => null);
  const result = [];
  // Bound simultaneous backend requests even for a full page of old Runs.
  for (let start = 0; start < runs.length; start += 8) {
    result.push(...await Promise.all(runs.slice(start, start + 8).map(async (run) => {
      const [pin, live, launch] = await Promise.allSettled([
        requestRecoveryPin({ ...scope, agentId: run.agentId }),
        livenessNow(scope, run.agentId, census),
        run.launchState === "prompt_delivery_uncertain" && supportsFirstPrompt(scope.backend.profile)
          ? collectRunLaunch({ ...scope, run }) : null,
      ]);
      const status = { ...unknown };
      if (pin.status === "fulfilled" && pin.value.pin) {
        status.recovery = pin.value.pin.pinned || pin.value.pin.kept ? "off" : "on";
      }
      if (live.status === "fulfilled") Object.assign(status, live.value);
      const start = launch.status === "fulfilled" && launch.value?.launch;
      if (start?.firstPrompt) status.firstPrompt = start.firstPrompt;
      if (start?.settlement) status.settlement = start.settlement;
      return { ...run, ...status };
    })));
  }
  return result;
}
