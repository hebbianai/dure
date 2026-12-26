// How many things wait for the person: the agents a human is blocking, the
// count the Next up chip leads with, and the team space's unread direct
// messages and mentions; an agent of both counts once, as unread (#2970).
// The app icon's badge and the menu bar item (#3098) show this one number.
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { readNextUp } from "@/lib/agents/nextUpNavigation";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { directConversations, watchDirectConversations } from "@/lib/team/direct/appDirectConversations";
import { conversationKey, type ConversationKey } from "@/lib/team/teamModel";
import { needYouOnly, sameTeamUnread, type TeamUnread } from "@/lib/team/teamUnread";
import { useTeamUnread } from "@/lib/team/teamUnreadStore";
import { agentKey, partyAgentId } from "@/lib/work/conversationList";
import { useFailedStarts } from "@/lib/work/failedStartStore";
import { useWorkListChoices } from "@/lib/work/workListStore";
import { waitingStarts } from "@/lib/work/workNeedsPerson";
import { readWorkConversationList, readWorkNeedsPerson } from "@/lib/work/workRows";
import { rowChoices } from "@/lib/work/workSections";
import { useStore } from "@/store";

let last: { inputs: readonly unknown[]; counted: TeamUnread; local: TeamUnread } | undefined;

export function readWorkUnread(): TeamUnread {
	return readCounts().counted;
}

/** Without a Work tab the rail includes just the local agents on Channels. */
export function readLocalUnread(): TeamUnread {
	return readCounts().local;
}

/** The rail, Dock and menu count the local workspace through the team
 * client (including notification choices) and servers through Work's rows.
 * Match unread senders to the app's agents by backend before passing their
 * ids to the needs-person count. Keep the snapshot across terminal output. */
function readCounts() {
	const team = useTeamUnread.getState();
	const list = directConversations();
	const { rows, sources } = list.getState();
	const { agents } = useStore.getState();
	const { starts, waits } = useFailedStarts.getState();
	const choices = useWorkListChoices.getState();
	const inputs = [team, rows, sources, agents, starts, waits, choices.hidden, readWorkNeedsPerson()];
	if (last && inputs.every((input, index) => input === last?.inputs[index])) return last;

	const here = rows.length ? list.workspaceOf(LOCAL_BACKEND_PROFILE)?.organization : undefined;
	// Work decides visibility, including attention and the newest message.
	// The team store decides exactly how many local words to omit. If it
	// sees a message first, its full count returns when the row catches up.
	// A second address can report that same hidden message, or already
	// have a newer one. Only the same message is hidden through both.
	const hidden = new Map<ConversationKey, number>();
	if (Object.keys(choices.hidden).length) {
		for (const row of readWorkConversationList(rows).rows) {
			const { direct } = row;
			if (!direct || !rowChoices(row, choices).hidden) continue;
			const { profile } = direct.source;
			const workspace = list.workspaceOf(profile)?.organization;
			if (profile !== LOCAL_BACKEND_PROFILE && here !== undefined && workspace === here) continue;
			hidden.set(conversationKey(workspace ?? profile, direct.conversation), direct.newest.seq);
		}
	}
	const local = visibleLocalUnread(team, hidden);
	let unread = local.agents;
	const told = new Set(local.unreadFrom.map((id) => agentKey(LOCAL_BACKEND_PROFILE, id)));
	const toldByServers = new Set<string>();
	// Two entries with different addresses can reach one backend, this
	// computer's too. The workspace says so, and each counts once.
	const counted = new Set<ConversationKey>();
	for (const row of rows) {
		const { profile } = row.source;
		if (profile === LOCAL_BACKEND_PROFILE || row.unread === 0) continue;
		const workspace = list.workspaceOf(profile)?.organization;
		if (workspace !== undefined && workspace === here) continue;
		const conversation = conversationKey(workspace ?? profile, row.conversation);
		if (hidden.get(conversation) === row.newest.seq) continue;
		// Add the words once, but match the agent through either entry.
		if (!counted.has(conversation)) {
			counted.add(conversation);
			unread += row.unread;
		}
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
	last = {
		inputs,
		counted: last && sameTeamUnread(last.counted, now) ? last.counted : now,
		local: last && sameTeamUnread(last.local, local) ? last.local : local,
	};
	return last;
}

/** Subtract each hidden DM's contribution once, even when its agent is
 * gone. A sender can still have unread words in another conversation. */
function visibleLocalUnread(team: TeamUnread, hidden: ReadonlyMap<ConversationKey, number>): TeamUnread {
	if (!team.personal || !hidden.size) return team;
	let agents = team.agents;
	const senders = new Set<string>();
	for (const [key, { unread, agentId }] of team.personal) {
		if (hidden.has(key)) agents -= unread;
		else if (agentId !== undefined) senders.add(agentId);
	}
	return { channels: team.channels, agents: Math.max(0, agents), unreadFrom: [...senders].sort() };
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
			state.recoveryWaits !== previous.recoveryWaits ||
			state.waitsForLead !== previous.waitsForLead
		) {
			changed();
		}
	});
	const stopTeam = useTeamUnread.subscribe(changed);
	const stopChoices = useWorkListChoices.subscribe((state, previous) => {
		if (state.hidden !== previous.hidden) changed();
	});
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
		stopChoices();
		stopDirect();
		stopWatch();
		stopStarts();
	};
}
