import type { AgentDisplayState } from "@/lib/agents/agentStateModel";
import { readerMessageWaits } from "@/lib/team/recentConversations";
import type { ListAgent, WorkConversationRow } from "@/lib/work/conversationList";
import { workRowUnfinishedKey } from "@/lib/work/unfinishedNotice";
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

type DisplayStates = Readonly<Record<string, AgentDisplayState | undefined>>;

export interface WorkFinishFacts {
	readonly nowMs: number;
	/** By backend-qualified row key. Only a confirmed normal turn is true. */
	readonly turns: ReadonlyMap<string, boolean>;
	/** Active unfinished-agent records keyed by `unfinishedKey(profile, agentId)` (#4859). */
	readonly unfinished?: Readonly<Record<string, unknown>>;
}

const DAY_MS = 24 * 60 * 60 * 1000;

/** Since when nothing was said to or by a row's live agent: its newest word,
 * the time the row shows. Without a conversation, since it was last active or
 * came to rest, whichever was first: its backend puts it to rest because it
 * was quiet, so that rest starts no new day. */
export function quietSince({ agent, direct, atMs }: WorkConversationRow): number | undefined {
	if (agent?.session !== "live") return undefined;
	if (direct) return atMs;
	const { activityAt, restingSince } = agent;
	return activityAt === undefined || restingSince === undefined
		? activityAt ?? restingSince
		: Math.min(activityAt, restingSince);
}

export function quietAt(row: WorkConversationRow): number {
	return (quietSince(row) ?? Infinity) + DAY_MS;
}

/** From when a last turn that can't be read any more keeps the row of an
 * agent at rest no longer. */
export function unreadableTurnEndsAt(agent: ListAgent | undefined): number {
	return (agent?.restingSince ?? Infinity) + 7 * DAY_MS;
}

/** A selector for the list's shared clock. Between deadlines its snapshot
 * stays identical and a tick costs two comparisons, whatever the list size. */
export function finishedClock(rows: readonly WorkConversationRow[]) {
	let from = -Infinity;
	let until = -Infinity;
	return (tick: number) => {
		// A clock correction while nobody subscribed must never fold early.
		const now = Math.min(tick, Date.now());
		if (now < from || now >= until) {
			from = now;
			until = Infinity;
			for (const row of rows) {
				for (const deadline of [quietAt(row), unreadableTurnEndsAt(row.agent)]) {
					if (deadline > now && deadline < until) until = deadline;
				}
			}
		}
		return from;
	};
}

/** Check the cheap facts before requesting a conversation's turn outcome.
 * Only `quietSince` counts, never another session or process clock. */
export function finishCandidate(
	row: WorkConversationRow,
	choices: WorkListChoices,
	displayStates: DisplayStates,
	nowMs: number,
) {
	const agent = row.agent;
	if (agent?.pinned !== undefined || agent?.needsPerson || row.waits || personMessageWaits(row)) return;
	const { section, markedUnread, hidden } = rowChoices(row, choices);
	if (hidden || markedUnread || section) return;
	if (!agent) return agentRemoved(row) ? "removed" : undefined;
	const state = displayStates[agent.id];
	if (state && state !== "waiting" && state !== "exited") return;
	if (agent.session === "ended") return "ended";
	if (state === "waiting" && nowMs >= quietAt(row)) return "quiet";
}

/** Only unfinished children keep their leads up. Propagate through nested
 * leads once, independent of list order and safe even for a cycle. */
export function collectActiveLeadKeys<R extends WorkConversationRow>(
	rows: readonly R[],
	choices: WorkListChoices,
	displayStates: DisplayStates,
	facts?: WorkFinishFacts,
): ReadonlySet<string> {
	const activeLeads = new Set<string>();
	const parents = new Map<string, string>();
	const none = new Set<string>();
	for (const row of rows) {
		const lead = row.agent?.lead ?? row.child?.lead;
		if (!lead || rowChoices(row, choices).hidden) continue;
		parents.set(row.key, lead);
		if (!isFinishedWorkRow(row, choices, displayStates, none, facts)) activeLeads.add(lead);
	}
	for (const key of activeLeads) {
		const parent = parents.get(key);
		if (parent) activeLeads.add(parent);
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
	displayStates: DisplayStates,
	activeLeadKeys: ReadonlySet<string>,
	facts?: WorkFinishFacts,
): boolean {
	if (activeLeadKeys.has(row.key)) return false;
	const unfinishedKey = workRowUnfinishedKey(row);
	if (unfinishedKey && facts?.unfinished && unfinishedKey in facts.unfinished) {
		return false;
	}
	const candidate = finishCandidate(row, choices, displayStates, facts?.nowMs ?? 0);
	if (!candidate) return false;
	const completed = facts?.turns.get(row.key);
	return candidate === "quiet" ? completed === true : completed !== false;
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
	stillFinished: (agentId: string) => boolean | Promise<boolean> = () => true,
): Promise<FinishedCleanupResult> {
	const removed: string[] = [];
	const failed: { agentId: string; error: unknown }[] = [];
	const total = agentIds.length;
	for (let index = 0; index < total; index += 1) {
		const agentId = agentIds[index];
		try {
			if (await stillFinished(agentId)) {
				await removeAgent(agentId);
				removed.push(agentId);
			}
		} catch (error) {
			failed.push({ agentId, error });
		}
		onProgress?.(index + 1, total);
	}
	return { removed, failed };
}
