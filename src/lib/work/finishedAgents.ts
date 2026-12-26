import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { readerMessageWaits } from "@/lib/team/recentConversations";
import type { WorkConversationRow } from "@/lib/work/conversationList";
import { rowChoices, type WorkListChoices } from "@/lib/work/workSections";

/** The app lists no agent for the row, and its backend says the agent was
 * removed: nobody is left to work there. A backend says the same of one whose
 * start it is still preparing; the person's message then waits, which keeps
 * the row (`personMessageWaits`). */
function agentRemoved(row: WorkConversationRow): boolean {
	const agents = row.agent ? [] : agentsOf(row);
	return agents.length > 0 && agents.every(({ here }) => here === false);
}

const agentsOf = (row: WorkConversationRow) => row.direct?.with.filter(({ kind }) => kind === "agent") ?? [];

/** Returns whether a row's direct conversation has an unanswered message or
 * pending prompt from the person. */
function personMessageWaits(row: WorkConversationRow): boolean {
	if (row.startWaits) return true;
	const direct = row.direct;
	if (!direct) return false;
	// A backend names the provider only of an agent it had, never of one whose
	// start is still being prepared. A removed one answers nothing any more.
	const answersNoMore = agentRemoved(row) && agentsOf(row).every(({ provider }) => provider !== undefined);
	return (
		(readerMessageWaits(direct) && !answersNoMore) ||
		Boolean(direct.notSent) ||
		direct.unread > 0 ||
		(direct.asking ?? 0) > 0
	);
}

/** Collects row keys of leads that still manage at least one active
 * (non-ended or waiting) agent, so those leads stay in the active sidebar
 * groups instead of collapsing into Finished. */
export function collectActiveLeadKeys<R extends WorkConversationRow>(
	rows: readonly R[],
	choices: WorkListChoices,
	displayStates: Readonly<Record<string, AgentDisplayState | undefined>>,
): ReadonlySet<string> {
	const activeLeads = new Set<string>();
	for (const row of rows) {
		const lead = row.agent?.lead;
		if (!lead) continue;
		const { hidden, markedUnread } = rowChoices(row, choices);
		if (hidden) continue;
		const state = displayStates[row.agent!.id];
		const active =
			row.agent!.session !== "ended" ||
			row.waits ||
			markedUnread ||
			row.agent!.needsPerson ||
			personMessageWaits(row) ||
			state === "working" ||
			state === "connecting";
		if (active) activeLeads.add(lead);
	}
	return activeLeads;
}

/** True when a Work row represents a cleanly finished or removed agent that can
 * move out of active groups into the collapsible Finished band.
 *
 * Pinned, urgent, unread, custom-sectioned, working, waiting-on-person,
 * unexpectedly-exited (`needsPerson`), or active-lead rows never fold into
 * Finished. */
export function isFinishedWorkRow(
	row: WorkConversationRow,
	choices: WorkListChoices,
	displayStates: Readonly<Record<string, AgentDisplayState | undefined>>,
	activeLeadKeys: ReadonlySet<string>,
): boolean {
	const agent = row.agent;
	if (agent ? agent.session !== "ended" : !agentRemoved(row)) return false;
	if (agent?.pinned !== undefined || agent?.needsPerson) return false;
	if (row.waits || personMessageWaits(row)) return false;
	const { section, markedUnread, hidden } = rowChoices(row, choices);
	if (hidden || markedUnread || section) return false;
	const state = agent && displayStates[agent.id];
	if (state === "working" || state === "connecting") return false;
	if (activeLeadKeys.has(row.key)) return false;
	return true;
}

/** Deduplicated agent IDs for finished rows that can be removed via the
 * desktop removal lifecycle. */
export function removableFinishedAgentIds(
	rows: readonly WorkConversationRow[],
): readonly string[] {
	const seen = new Set<string>();
	const ids: string[] = [];
	for (const row of rows) {
		const id = row.agent?.id;
		if (!id || seen.has(id)) continue;
		seen.add(id);
		ids.push(id);
	}
	return ids;
}

export interface FinishedCleanupResult {
	readonly removed: readonly string[];
	readonly failed: readonly { readonly agentId: string; readonly error: unknown }[];
}

/** Removes finished agents sequentially through the canonical non-destructive
 * remover, continuing past individual failures so remaining finished agents
 * are still cleaned up. */
export async function cleanupFinishedAgents(
	agentIds: readonly string[],
	removeAgent: (agentId: string) => Promise<void>,
	onProgress?: (done: number, total: number) => void,
): Promise<FinishedCleanupResult> {
	const removed: string[] = [];
	const failed: { agentId: string; error: unknown }[] = [];
	const total = agentIds.length;
	for (let index = 0; index < total; index += 1) {
		const agentId = agentIds[index];
		try {
			await removeAgent(agentId);
			removed.push(agentId);
		} catch (error) {
			failed.push({ agentId, error });
		}
		onProgress?.(index + 1, total);
	}
	return { removed, failed };
}
