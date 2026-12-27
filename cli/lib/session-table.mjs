// The `dure ls` table: one row a Session, its Session and workspace IDs as
// short-id.mjs shows them, which every command that takes them accepts
// (session-pair.mjs). Columns keep their places, since scripts read them by
// position. --json keeps each ID whole.
import { modelColumn } from "./agent-turn-model.mjs";
import { formatDuration } from "./hub-run-records.mjs";
import { continuesColumn } from "./recovery-waits.mjs";
import { restingFor } from "./resting-agents.mjs";
import { calledNow } from "./run-agent-selection.mjs";
import { activityColumn, heldColumn } from "./session-activity.mjs";
import { hostBuildColumn } from "./session-host-build.mjs";
import { namingProjection } from "./session-naming.mjs";
import { nameOrShortId, shortIds } from "./short-id.mjs";

export const SESSION_TABLE_HEADER =
  "SESSION\tWORKSPACE\tPROVIDER\tPID\tLIVE\tCPU\tPROCS\tCWD\tACTIVITY\tIDLE\tHELD\tAGENTS\tACCOUNT\tFAILURE\tPROGRESS\tHOST\tCONTINUES\tMODEL";

/** The Agents a row names: those of the app's list, which takes each by its
 * short ID (client-registry.mjs), or else those the backend names, whole. */
function rowAgents(session) {
  const named = namingProjection(session);
  return { ...named, listed: named === session.clientProjection };
}

/** How the table of `sessions` shows its IDs (shortIds): the Session and
 * workspace IDs and the IDs of listed Agents it names by ID, for want of a
 * name. */
export const sessionTableIds = (sessions) => shortIds(sessions.flatMap((session) => {
  const named = rowAgents(session);
  return [session.sessionId, session.workspaceId, ...(named.listed ? named.agents.map((agent) => agent.id) : [])];
}));

/** An Agent as a row names it: by the name its backend keeps for it before
 * the one of the list that names the row, as a Run is called (calledNow);
 * short when it is the ID of an Agent the app lists. */
const agentCell = (agent, show) => nameOrShortId(
  calledNow({ givenName: agent.givenName, name: agent.displayName ?? agent.name ?? agent.id }), agent.id, show) ?? "?";

export function sessionTableRow(session, show = sessionTableIds([session])) {
  const named = rowAgents(session);
  return [
    show(session.sessionId),
    show(session.workspaceId),
    session.provider.id,
    session.provider.pid,
    session.resting ? restingFor(session.resting.sinceMs, session.liveness.observedAtMs) : session.liveness.state,
    // Percent of one CPU, like top: a Session keeping two cores busy reads 200%.
    session.processLoad ? `${session.processLoad.cpuPercent}%` : "-",
    session.processLoad?.processCount ?? "-",
    session.cwd ?? "-",
    activityColumn(session),
    // The age the Host measured, so the column does not grow while it is read.
    session.runtime?.semanticIdleMs ? formatDuration(Number(session.runtime.semanticIdleMs)) : "-",
    heldColumn(session),
    named.agents.map((agent) => agentCell(agent, named.listed ? show : (id) => id)).join(",") || "-",
    named.state === "current" ? named.agents.map((agent) => agent.accountReference ?? "unknown").join(",") : "unknown",
    session.failure
      ? `${session.failure.code} (${session.failure.correlationId})`
      : "-",
    session.runtime?.agentRuntimeState?.progress?.progress_unconfirmed ? "progress_unconfirmed" : session.runtime?.agentRuntimeState?.progress?.report.phase ?? "unknown",
    hostBuildColumn(session),
    continuesColumn(session),
    modelColumn(session),
  ].join("\t");
}
