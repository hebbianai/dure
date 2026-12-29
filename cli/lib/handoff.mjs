// Advice for a handoff uses the same live rows and names as dure ls --alive.
import { activityColumn } from "./session-activity.mjs";
import { collectAliveSessionQuery } from "./session-census.mjs";
import { withBackendProjections, withFolderQuestions } from "./session-query-collector.mjs";
import { namingProjection } from "./session-naming.mjs";
import { sessionAgentState } from "./session-runtime-projection.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";

const list = withFolderQuestions(withBackendProjections(collectAliveSessionQuery));
function isCaller(agent, env, caller) {
  if (agent.id === env?.DURE_AGENT_ID || agent.id === caller?.agentId) return true;
  if (env?.HMUX_SESSION_ID && agent.sessionId === env.HMUX_SESSION_ID) return true;
  const session = caller?.session;
  return session && agent.sessionId === session.sessionId && agent.workspaceId === session.workspaceId;
}
const label = (value) => String(value ?? "").replace(/[\p{Cc}\p{Cf}\p{Zl}\p{Zp}]/gu, " ").trim().slice(0, 100);

async function roster({ backend, registry, requestBackend, collect = list }) {
  const report = await collect({ action: "list", backend, registry, requestBackend,
    deadlineMs: 1000, signal: AbortSignal.timeout(1500) });
  if (report.kind !== "dure.sessions.list") return null;
  const agents = [];
  let complete = report.aliveComplete ?? report.complete;
  for (const row of report.sessions) {
    if (row.liveness.state !== "alive") {
      if (row.liveness.state !== "exited") complete = false;
      continue;
    }
    const projection = namingProjection(row);
    const state = sessionAgentState(row);
    if (projection.state !== "current" || projection.agents.length !== 1 || !state) {
      if (row.provider?.id !== "local-shell") complete = false;
      continue;
    }
    const [{ id, name }] = projection.agents;
    if (!isDureDomainIdV1(id) || state.lifecycle !== "running") continue;
    const idle = activityColumn(row) === "waiting" && !row.heldPrompts && !row.chatRuntime?.queuedInputs;
    agents.push({ id, name, sessionId: row.sessionId, workspaceId: row.workspaceId, idle });
  }
  return { agents, complete };
}

export async function missingTargetHint(scope) {
  try {
    const { backend, backendSpecified, environment, target, source } = scope;
    const result = await roster(scope);
    if (!result) return "";
    const selected = backendSpecified || backend.profile.transport.kind !== "local" ? ["--backend", backend.profile.id] : [];
    const idle = result.agents.filter((a) => a.idle && !isCaller(a, environment) && a.id !== target && a.name !== target);
    const file = typeof source === "string" && source === label(source) ? source : null;
    const brief = file ?? "brief.md";
    const save = file ? "" : " Save the task in brief.md first.";
    if (idle.length) return "\nIdle agents on this backend." + save + "\n" + idle.slice(0, 5).map((a) =>
      `  ${label(a.name) || a.id}  ${dureCommandLine(["send", ...selected, a.id, "--file", brief])}`).join("\n");
    if (!result.complete) return "";
    return `\nNo idle agents available.${save} To start one for a new task, use ${dureCommandLine(["run", ...selected, "--prompt-file", brief])}.`;
  } catch {
    // A failed lookup must leave the original delivery outcome intact.
    return "";
  }
}

// A claim under another agent's name is that agent's work, whoever recorded it.
// A named claim can outlive its holder, so otherwise go by the recorded Agent
// ID or Session. Never pick the first of two namesakes.
export async function issueOwners(scope, claims, issue) {
  const matching = claims.filter(({ claim }) => claim.issue === issue);
  if (!matching.length) return [];
  const result = await roster(scope);
  if (!result) return [];
  const owners = new Map();
  for (const { claim, agentId } of matching) {
    const named = claim.sessionId ? [] : result.agents.filter((a) =>
      a.id === claim.holder || (result.complete && a.name === claim.holder));
    const matches = named.length ? named : result.agents.filter((a) => agentId != null
      ? a.id === agentId
      : claim.sessionId && a.sessionId === claim.sessionId && (!claim.workspaceId || a.workspaceId === claim.workspaceId));
    if (matches.length !== 1 || isCaller(matches[0], scope.environment, scope.caller)) continue;
    const [{ id, name, idle }] = matches;
    owners.set(id, { agentId: id, name: label(name) || id, idle });
  }
  return [...owners.values()];
}
