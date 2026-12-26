import { agentDisplayName, agentNameKey } from "./client-registry.mjs";
import { isDureDomainIdV1 } from "./contracts/protocol-identity.mjs";
import { dureCommandLine } from "./dure-command-line.mjs";
import { calledNow } from "./run-agent-selection.mjs";
import { namingProjection } from "./session-naming.mjs";
import { sessionAgentState, settledStopReason } from "./session-runtime-projection.mjs";

/** Count distinct agents, never retained sessions or stale bindings. Profiles
 * folded by the census can still contribute a better-named row to the same host.
 * An agent goes by the name its row shows (calledNow): the one its backend
 * keeps for it, where the listing read it, before the list's. */
export function liveAgentNames(report, excludeId) {
  const profiles = new Map(report.backends?.map((entry) => [entry.backendProfileId, entry]));
  const groups = new Map();
  for (const session of report.sessions) {
    if (session.liveness.state !== "alive") continue;
    const named = namingProjection(session);
    if (named.state !== "current") continue;
    const profile = session.backendProfileId ?? report.source.profileId ?? "local";
    const backendProfileId = profiles.get(profile)?.sameBackendAs ?? profile;
    const source = profiles.get(backendProfileId) ?? report;
    for (const agent of named.agents) {
      const name = calledNow({ givenName: agent.givenName, name: agentDisplayName(agent) });
      const key = agentNameKey(name);
      if (!key || !isDureDomainIdV1(agent.id) || agent.id === excludeId) continue;
      const identity = JSON.stringify([backendProfileId, key]);
      const group = groups.get(identity) ?? { backendProfileId, name, ids: new Set(), failed: new Set(),
        atLeast: !source.inventoryComplete || !source.observationComplete || !source.aliveComplete };
      group.ids.add(agent.id);
      // Older Hosts can report the settled error without a reason. A Chat
      // runtime also uses error while parked, so require its turn failure.
      const state = sessionAgentState(session);
      if (session.chatRuntime ? state.turnFailure : state?.attention === "error" && settledStopReason(state) !== undefined) {
        group.failed.add(agent.id);
      }
      groups.set(identity, group);
    }
  }
  return Array.from(groups.values(), ({ backendProfileId, name, ids, failed, atLeast }) => ({
    backendProfileId, name, count: ids.size, failedTurnCount: failed.size, agentIds: [...ids], atLeast,
  }));
}

function description(group, verb) {
  const { backendProfileId, count, atLeast, name, failedTurnCount } = group;
  return `Backend ${backendProfileId} ${verb} ${atLeast ? "at least " : ""}${count} live ${count === 1 ? "agent" : "agents"} ` +
    `named ${JSON.stringify(name)}. ${failedTurnCount} failed to start the last turn.`;
}

export function duplicateAgentLine(group) {
  const command = dureCommandLine(["remove", ...group.agentIds, "--backend", group.backendProfileId, "--yes"]);
  return `${description(group, "has")} To remove them: ${command}`;
}

export function launchNamesakeLine(group) {
  const command = dureCommandLine(["ls", "--backend", group.backendProfileId, "--alive"]);
  return `${description(group, "already has")} ${group.agentIds.join(", ")}. See ${command}`;
}
