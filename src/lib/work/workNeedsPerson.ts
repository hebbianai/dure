// Which needs for the person hold Work's rows and the counts that lead to
// them (#3407): Work's list on the desktop and the phone, the rail's Work
// count, the Next up chip and the app's waiting count. The agent's own pane,
// its team line and Spaces read the needs-person authority itself
// (`needsPersonOf`), so they keep an exit's notice with Resume.
import type { NeedsPerson, NeedsPersonMap } from "@/lib/agents/needsPerson";
import { newestIsReaders, recentAgent } from "@/lib/team/recentConversations";
import type { TeamRecentConversation } from "@/lib/team/teamModel";

/** Whether a need holds the agent's Work row, and the counts, for the
 * person. Every need does but an exit its Host recorded, which holds them
 * only while the person's own message is the newest in their conversation
 * with it (`messageWaits`): the one the exit cut off. Where the agent's own
 * words came last, nothing the person asked was lost: its row reads "Exited
 * unexpectedly" with the plain ended look and stands by its time. */
export function needsPersonOnWork(need: Pick<NeedsPerson, "reason"> | undefined, messageWaits: boolean): boolean {
	return need !== undefined && (need.reason !== "unexpected_exit" || messageWaits);
}

/** The agents whose conversation with the person ends with the person's own
 * words, by agent id, as the needs-person map keys them. */
export function messageWaitsOn(conversations: readonly TeamRecentConversation[]): ReadonlySet<string> {
	const on = new Set<string>();
	for (const row of conversations) {
		const agentId = recentAgent(row)?.agentId;
		if (agentId !== undefined && newestIsReaders(row)) on.add(agentId);
	}
	return on;
}

/** The needs-person map as Work holds it (`needsPersonOnWork`), over the
 * person's conversations with their agents: the same map when it leaves
 * nothing out. The agents in `unread` are on a backend whose conversations
 * aren't read yet, which can't say whose words came last: their exits stay. */
export function workNeedsPerson(
	needs: NeedsPersonMap,
	conversations: readonly TeamRecentConversation[],
	unread: ReadonlySet<string> = new Set(),
): NeedsPersonMap {
	let waits: ReadonlySet<string> | undefined;
	let kept: Map<string, NeedsPerson> | undefined;
	for (const [agentId, need] of needs) {
		if (need.reason !== "unexpected_exit" || unread.has(agentId)) continue;
		waits ??= messageWaitsOn(conversations);
		if (needsPersonOnWork(need, waits.has(agentId))) continue;
		kept ??= new Map(needs);
		kept.delete(agentId);
	}
	return kept ?? needs;
}
