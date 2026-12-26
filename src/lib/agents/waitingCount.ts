// How many things wait for the person: the agents a human is blocking, the
// count the Next up chip leads with, and the team space's unread direct
// messages and mentions; an agent of both counts once, as unread (#2970).
// The app icon's badge and the menu bar item (#3098) show this one number.
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { readNextUp } from "@/lib/agents/nextUpNavigation";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { needYouOnly } from "@/lib/team/teamUnread";
import { useTeamUnread } from "@/lib/team/teamUnreadStore";
import { useFailedStarts } from "@/lib/work/failedStartStore";
import { useStore } from "@/store";

/** The number as the stores hold it now. Results stay off it, as they stay
 * quiet on the chip. */
export function waitingCount(): number {
	const unread = useTeamUnread.getState();
	const needsYou = needYouOnly(
		readNextUp().needsYou.map((entry) => entry.agentId),
		unread,
	);
	return needsYou + unread.channels + unread.agents;
}

/** Calls `changed` whenever a fact the number reads may have changed, until
 * the returned function is called. */
export function followWaitingCount(changed: () => void): () => void {
	// The same facts the needs-person map reads. Session metadata changes with
	// every output; while its exit capsules stay the same, the cached map and
	// so the number stay as they were.
	const stopApp = useStore.subscribe((state, previous) => {
		if (
			state.agents !== previous.agents ||
			state.hmuxSessionMetadata !== previous.hmuxSessionMetadata
		) {
			changed();
		}
	});
	const stopAttention = useAgentAttention.subscribe((state, previous) => {
		if (
			state.displayStates !== previous.displayStates ||
			state.waitingSince !== previous.waitingSince ||
			state.waitsForLead !== previous.waitsForLead
		) {
			changed();
		}
	});
	const stopTeam = useTeamUnread.subscribe(changed);
	// An exit counts while the person's message waits for its agent
	// (`workNeedsPerson`): the conversations say when it does.
	const stopDirect = directConversations().subscribe(changed);
	// So do a start that failed with their message in it (#3532) and one that
	// waits for their answer, a schedule's run too (#3460).
	const stopStarts = useFailedStarts.subscribe((state, previous) => {
		if (state.starts !== previous.starts || state.waits !== previous.waits || state.schedules !== previous.schedules)
			changed();
	});
	return () => {
		stopApp();
		stopAttention();
		stopTeam();
		stopDirect();
		stopStarts();
	};
}
