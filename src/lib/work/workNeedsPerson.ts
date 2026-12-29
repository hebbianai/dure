// Which needs for the person hold Work's rows and the counts that lead to
// them (#3407): Work's list on the desktop and the phone, the rail's Work
// count, the Next up chip and the app's waiting count. The agent's own pane,
// its team line and Spaces read the needs-person authority itself
// (`needsPersonOf`), so they keep an exit's notice with Resume.
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import {
	type NeedsPerson,
	type NeedsPersonMap,
	type StartNeedReason,
	waitsForPerson as agentWaitsForPerson,
} from "@/lib/agents/needsPerson";
import {
	structuredActivityDisplayState,
	type StructuredAgentRuntimeTiers,
} from "@/lib/agents/structuredAgentRuntime";
import {
	liveDirectAgentId,
	readerMessageUnanswered,
	readerMessageWaits,
	recentAgent,
} from "@/lib/team/recentConversations";
import type { TeamRecentConversation } from "@/lib/team/teamModel";
import { agentKey, type ListDirect, partyAgentId, type WorkConversationRow } from "@/lib/work/conversationList";
import type { Agent } from "@/types";

interface StartingAgent {
	agentId: string;
	name: string;
	unlisted?: { profile: string; sinceMs: number; lead?: string };
}

interface WaitingStart {
	agentId: string;
	reason: StartNeedReason;
	sinceMs: number;
	child?: WorkConversationRow["child"];
}

/** Whether a need holds the agent's Work row, and the counts, for the
 * person. Every need does but an exit its Host recorded, which holds them
 * only while the person's message has no answer. Otherwise the row reads
 * "Exited unexpectedly" with the plain ended look and stands by its time. */
export function needsPersonOnWork(need: Pick<NeedsPerson, "reason"> | undefined, unanswered: boolean): boolean {
	return need !== undefined && (need.reason !== "unexpected_exit" || unanswered);
}

/** The agents with no answer yet to the person's last message, keyed as in
 * the needs-person map. */
export function unansweredBy(conversations: readonly TeamRecentConversation[]): ReadonlySet<string> {
	const on = new Set<string>();
	for (const row of conversations) {
		const agentId = recentAgent(row)?.agentId;
		if (agentId !== undefined && readerMessageUnanswered(row)) on.add(agentId);
	}
	return on;
}

/** The rows whose agent has not started and needs the person, by row key: its
 * start waits for their answer about its folder (#3460), it stopped at a
 * sign-in, or it failed and their message still waits for another try (#3532).
 * Only they can answer the first two, whoever gave the order (#4436). A start
 * that nothing can go on with holds no message, and one whose folder they
 * declined waits for nothing. */
export function waitingStarts(
	{ starts, waits }: {
		readonly starts: ReadonlyMap<string, StartingAgent & { onlyRemove?: true; folderDeclined?: true; login?: object }>;
		readonly waits: ReadonlyMap<string, StartingAgent>;
	},
	conversations: readonly ListDirect[],
	agents: readonly { readonly id: string }[],
): ReadonlyMap<string, WaitingStart> {
	const waiting = new Map<string, WaitingStart>();
	if (starts.size === 0 && waits.size === 0) return waiting;
	const listed = new Set(agents.map(({ id }) => id));
	// A child's login or folder can need the person before either a
	// conversation or a runtime exists. Never count the order as unread.
	for (const [key, { agentId, name, unlisted }] of [...starts, ...waits]) {
		if (!unlisted || listed.has(agentId) || (starts.get(key)?.folderDeclined && !waits.has(key))) continue;
		const { profile, sinceMs, lead } = unlisted;
		waiting.set(key, {
			agentId, reason: waits.has(key) ? "folder_trust" : "start_failed",
			sinceMs, child: { agentId, name, profile, lead },
		});
	}
	for (const row of conversations) {
		const agentId = partyAgentId(row);
		if (agentId === undefined || listed.has(agentId)) continue;
		const key = agentKey(row.source.profile, agentId);
		const start = starts.get(key);
		const sinceMs = row.newest.atMs;
		if (waits.has(key)) waiting.set(key, { agentId, reason: "folder_trust", sinceMs });
		else if (start?.login || (start && !start.onlyRemove && readerMessageWaits(row))) waiting.set(key, { agentId, reason: "start_failed", sinceMs });
	}
	return waiting;
}

/** The map with the schedules that wait for the person's answer about a folder
 * (#3460). Work has no row for one, so Next up and the app's waiting count add
 * them; the rail counts them on Automations. */
export function withWaitingSchedules(
	needs: NeedsPersonMap,
	schedules: ReadonlyMap<string, { readonly sinceMs: number }>,
	agentIds: readonly string[],
): NeedsPersonMap {
	const waiting = [...schedules].filter(([agentId]) => !needs.has(agentId) && !agentIds.includes(agentId));
	if (waiting.length === 0) return needs;
	return new Map([
		...needs,
		...waiting.map(([agentId, { sinceMs }]) => [agentId, { reason: "folder_trust" as const, sinceMs }] as const),
	]);
}

/** The needs-person map as Work holds it (`needsPersonOnWork`), over the
 * person's conversations with their agents: the same map when it leaves
 * nothing out. The agents in `unread` are on a backend whose conversations
 * aren't read yet, which can't say whose words came last: their exits stay.
 * `starts` are the agents not started that wait (`waitingStarts`). */
export function workNeedsPerson(
	needs: NeedsPersonMap,
	conversations: readonly TeamRecentConversation[],
	unread: ReadonlySet<string> = new Set(),
	starts: ReturnType<typeof waitingStarts> = new Map(),
): NeedsPersonMap {
	let unanswered: ReadonlySet<string> | undefined;
	let kept: Map<string, NeedsPerson> | undefined;
	for (const [agentId, need] of needs) {
		if (need.reason !== "unexpected_exit" || unread.has(agentId)) continue;
		unanswered ??= unansweredBy(conversations);
		if (needsPersonOnWork(need, unanswered.has(agentId))) continue;
		kept ??= new Map(needs);
		kept.delete(agentId);
	}
	for (const { agentId, reason, sinceMs } of starts.values()) {
		kept ??= new Map(needs);
		kept.set(agentId, { reason, sinceMs });
	}
	return kept ?? needs;
}

const NO_UNLISTED_WAITS: ReadonlySet<string> = new Set();

/** Unlisted Work direct conversations whose backend chat activity reports
 * that the agent waits on a person (approval, question, sign-in, or error),
 * by Work row key. */
export function unlistedChatWaits(
	tiers: StructuredAgentRuntimeTiers | undefined,
	conversations: readonly ListDirect[],
	agents: readonly Pick<Agent, "id" | "interactionProfile" | "runtimeBinding">[],
): ReadonlySet<string> {
	if (!tiers || conversations.length === 0) return NO_UNLISTED_WAITS;
	const listed = new Set(
		agents.map((agent) => agentKey(agentBackendProfileId(agent), agent.id)),
	);
	let waiting: Set<string> | undefined;
	for (const row of conversations) {
		const agentId = liveDirectAgentId(row);
		if (!agentId) continue;
		const key = agentKey(row.source.profile, agentId);
		if (listed.has(key)) continue;
		const activity = tiers[row.source.profile]?.[agentId];
		if (!activity) continue;
		if (agentWaitsForPerson(structuredActivityDisplayState(activity))) {
			waiting ??= new Set();
			waiting.add(key);
		}
	}
	return waiting ?? NO_UNLISTED_WAITS;
}
