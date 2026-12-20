// The `dure ls` table: one row a Session, and one ID a row, the Session's,
// as short-id.mjs shows it. --json keeps each ID whole, and the workspace too.
import { formatDuration } from "./hub-run-records.mjs";
import { continuesColumn } from "./recovery-waits.mjs";
import { activityColumn, heldColumn } from "./session-activity.mjs";
import { hostBuildColumn } from "./session-host-build.mjs";
import { namingProjection } from "./session-naming.mjs";
import { nameOrShortId, shortIds } from "./short-id.mjs";

export const SESSION_TABLE_HEADER =
  "SESSION\tPROVIDER\tPID\tLIVE\tCPU\tPROCS\tCWD\tACTIVITY\tIDLE\tHELD\tAGENTS\tACCOUNT\tFAILURE\tPROGRESS\tHOST\tCONTINUES";

/** How the table of `sessions` shows its IDs (shortIds): the Session IDs and
 * the IDs of Agents it names by ID, for want of a name. */
export const sessionTableIds = (sessions) => shortIds(sessions.flatMap((session) =>
  [session.sessionId, ...namingProjection(session).agents.map((agent) => agent.id)]));

/** A Session as its row shows it: short where its beginning selects it again,
 * because an Agent of the app's list runs in it (matchingAgents); whole
 * otherwise, such as a shell's. */
const sessionCell = (session, show) =>
  (session.clientProjection.agents.length > 0 ? show(session.sessionId) : session.sessionId);

/** An Agent as a row names it: by its name, short when it is the Agent's ID. */
const agentCell = (agent, show) => nameOrShortId(agent.displayName ?? agent.name ?? agent.id, agent.id, show) ?? "?";

export function sessionTableRow(session, show = sessionTableIds([session])) {
  const named = namingProjection(session);
  return [
    sessionCell(session, show),
    session.provider.id,
    session.provider.pid,
    session.liveness.state,
    // Percent of one CPU, like top: a Session keeping two cores busy reads 200%.
    session.processLoad ? `${session.processLoad.cpuPercent}%` : "-",
    session.processLoad?.processCount ?? "-",
    session.cwd ?? "-",
    activityColumn(session),
    // The age the Host measured, so the column does not grow while it is read.
    session.runtime?.semanticIdleMs ? formatDuration(Number(session.runtime.semanticIdleMs)) : "-",
    heldColumn(session),
    named.agents.map((agent) => agentCell(agent, show)).join(",") || "-",
    named.state === "current" ? named.agents.map((agent) => agent.accountReference ?? "unknown").join(",") : "unknown",
    session.failure
      ? `${session.failure.code} (${session.failure.correlationId})`
      : "-",
    session.runtime?.agentRuntimeState?.progress?.progress_unconfirmed ? "progress_unconfirmed" : session.runtime?.agentRuntimeState?.progress?.report.phase ?? "unknown",
    hostBuildColumn(session),
    continuesColumn(session),
  ].join("\t");
}
