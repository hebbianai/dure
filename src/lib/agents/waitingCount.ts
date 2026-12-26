// How many things wait for the person: the agents a human is blocking, the
// count the Next up chip leads with, and the team space's unread direct
// messages and mentions; an agent of both counts once, as unread (#2970).
// The app icon's badge and the menu bar item (#3098) show this one number.
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { readNextUp } from "@/lib/agents/nextUpNavigation";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { directConversations, watchDirectConversations } from "@/lib/team/direct/appDirectConversations";
import { needYouOnly, sameTeamUnread, type TeamUnread } from "@/lib/team/teamUnread";
import { useTeamUnread } from "@/lib/team/teamUnreadStore";
import { agentKey, partyAgentId } from "@/lib/work/conversationList";
import { useFailedStarts } from "@/lib/work/failedStartStore";
import { waitingStarts } from "@/lib/work/workNeedsPerson";
import { useStore } from "@/store";

let last: { inputs: readonly unknown[]; counted: TeamUnread } | undefined;

/** The rail, Dock and menu count the local workspace through the team
 * client (including notification choices) and servers through Work's rows.
 * Match unread senders to the app's agents by backend before passing their
 * ids to the needs-person count. Keep the snapshot across terminal output. */
export function readWorkUnread(): TeamUnread {
	const team = useTeamUnread.getState();
	const list = directConversations();
	const { rows, sources } = list.getState();
	const { agents } = useStore.getState();
	const { starts, waits } = useFailedStarts.getState();
	const inputs = [team, rows, sources, agents, starts, waits];
	if (last && inputs.every((input, index) => input === last?.inputs[index])) return last.counted;
	const told = new Set(team.unreadFrom.map((id) => agentKey(LOCAL_BACKEND_PROFILE, id)));
	const toldByServers = new Set<string>();
	// Two entries with different addresses can reach one backend, this
	// computer's too. The workspace says so, and each counts once.
	const counted = new Set<string>();
	let unread = team.agents;
	for (const row of rows) {
		const { profile } = row.source;
		if (profile === LOCAL_BACKEND_PROFILE || row.unread === 0) continue;
		const workspace = list.workspaceOf(profile)?.organization;
		if (workspace !== undefined && workspace === list.workspaceOf(LOCAL_BACKEND_PROFILE)?.organization) continue;
		const conversation = `${workspace ?? profile}\n${row.conversation}`;
		if (counted.has(conversation)) continue;
		counted.add(conversation);
		unread += row.unread;
		const id = partyAgentId(row);
		if (id) {
			told.add(agentKey(profile, id));
			toldByServers.add(id);
		}
	}
	const listed = new Set(sources.map(({ profile }) => profile));
	const unreadFrom: string[] = [];
	if (told.size) {
		for (const agent of agents) {
			const profile = agentBackendProfileId(agent);
			// The list asks a server through one entry. An agent that runs through
			// another entry to it is known by its id.
			if (told.has(agentKey(profile, agent.id)) || (!listed.has(profile) && toldByServers.has(agent.id)))
				unreadFrom.push(agent.id);
		}
		// A start waiting on the person has a Work row before it has an app agent.
		for (const [key, { agentId }] of waitingStarts({ starts, waits }, rows, agents)) {
			if (told.has(key)) unreadFrom.push(agentId);
		}
	}
	const now = { channels: team.channels, agents: unread, unreadFrom };
	// The list changes with every delivery; a count that stays keeps its object.
	last = { inputs, counted: last && sameTeamUnread(last.counted, now) ? last.counted : now };
	return last.counted;
}

/** The number as the stores hold it now. Results stay off it, as they stay
 * quiet on the chip. */
export function waitingCount(): number {
	const unread = readWorkUnread();
	const needsYou = needYouOnly(
		readNextUp().needsYou.map((entry) => entry.agentId),
		unread,
	);
	return needsYou + unread.channels + unread.agents;
}

/** Calls `changed` whenever a fact the number reads may have changed, until
 * the returned function is called. */
export function followWaitingCount(changed: () => void): () => void {
	// Hold the list here so the rail still counts when there is no tray.
	const stopWatch = watchDirectConversations();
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
			state.waitsForLead !== previous.waitsForLead ||
			state.restingAfterFailure !== previous.restingAfterFailure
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
		stopWatch();
		stopStarts();
	};
}
