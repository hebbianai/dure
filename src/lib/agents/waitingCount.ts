// How many things wait for the person: the agents a human is blocking, the
// count the Next up chip leads with, and the team space's unread direct
// messages and mentions; an agent of both counts once, as unread (#2970).
// So does an agent of whom nobody knows whether it has the person's message
// (#4301): its row waits in Work's list, and the number and the list agree.
// A stopped one's row only says so, and the number leaves it out, where the
// list pairs the conversation with that agent.
// The app icon's badge and the menu bar item (#3098) show this one number.
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { listedDisplayStates, useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { readNeedsPerson } from "@/lib/agents/needsPersonFacts";
import { readNextUp } from "@/lib/agents/nextUpNavigation";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { directConversations, watchDirectConversations } from "@/lib/team/direct/appDirectConversations";
import { conversationKey, type ConversationKey, conversationOf } from "@/lib/team/teamModel";
import { needYouOnly, sameTeamUnread, type TeamUnread } from "@/lib/team/teamUnread";
import { useTeamUnread } from "@/lib/team/teamUnreadStore";
import { agentKey, partyAgentId, sessionOfState, unconfirmedWaits } from "@/lib/work/conversationList";
import { useFailedStarts } from "@/lib/work/failedStartStore";
import { useWorkListChoices } from "@/lib/work/workListStore";
import { needsPersonOnWork, waitingStarts } from "@/lib/work/workNeedsPerson";
import { readWorkConversationList, readWorkNeedsPerson } from "@/lib/work/workRows";
import { hiddenAt, hiddenMessage, rowChoices, type WorkListChoices } from "@/lib/work/workSections";
import { useStore } from "@/store";

type Snapshot = { inputs: readonly unknown[]; counted: TeamUnread };
let last: Snapshot | undefined;
let lastLocal: Snapshot | undefined;

/** Without a Work tab the rail includes just the local agents on Channels. */
export function readLocalUnread(): TeamUnread {
	const team = useTeamUnread.getState();
	const { hidden } = useWorkListChoices.getState();
	const needs = readNeedsPerson();
	const { agents } = useStore.getState();
	const inputs = [team, hidden, needs, agents];
	if (lastLocal && inputs.every((input, index) => input === lastLocal?.inputs[index])) return lastLocal.counted;

	const attention = new Set<string>();
	// Without the direct list we can't confirm a waiting message after an
	// exit, an unsent answer, an open question or a waiting start.
	for (const agent of agents) {
		if (needsPersonOnWork(needs.get(agent.id), false)) attention.add(agentKey(agentBackendProfileId(agent), agent.id));
	}
	const now = visibleLocalUnread(team, hidden, attention);
	lastLocal = { inputs, counted: lastLocal && sameTeamUnread(lastLocal.counted, now) ? lastLocal.counted : now };
	return lastLocal.counted;
}

/** The rail, Dock and menu count the local workspace through the team
 * client (including notification choices) and servers through Work's rows.
 * Match unread senders to the app's agents by backend before passing their
 * ids to the needs-person count. Keep the snapshot across terminal output. */
export function readWorkUnread(): TeamUnread {
	const team = useTeamUnread.getState();
	const list = directConversations();
	const { rows, sources } = list.getState();
	const { agents, structuredAgentRuntimeTiers } = useStore.getState();
	const { starts, waits } = useFailedStarts.getState();
	const choices = useWorkListChoices.getState();
	// The states Work's list reads its agents' sessions from.
	const states = listedDisplayStates(useAgentAttention.getState());
	const inputs = [team, rows, sources, agents, structuredAgentRuntimeTiers, starts, waits, choices.hidden, readWorkNeedsPerson(), states];
	if (last && inputs.every((input, index) => input === last?.inputs[index])) return last.counted;

	const here = rows.length ? list.workspaceOf(LOCAL_BACKEND_PROFILE)?.organization : undefined;
	// Two addresses can show different messages and have different marks.
	// Filter each row before counting the visible conversations once.
	const hidden = new Set<string>();
	const attention = new Set<string>();
	if (Object.keys(choices.hidden).length) {
		for (const row of readWorkConversationList(rows).rows) {
			const choice = rowChoices(row, choices);
			if (!choice.canHide) attention.add(row.key);
			if (choice.hidden && row.direct) hidden.add(row.direct.key);
		}
	}
	const local = visibleLocalUnread(team, choices.hidden, attention);
	let unread = local.agents;
	const told = new Set(local.unreadFrom.map((id) => agentKey(LOCAL_BACKEND_PROFILE, id)));
	const toldByServers = new Set<string>();
	// Two entries with different addresses can reach one backend, this
	// computer's too. The workspace says so, and each counts once.
	const counted = new Set<ConversationKey>();
	for (const row of rows) {
		const { profile } = row.source;
		if (profile === LOCAL_BACKEND_PROFILE || row.unread === 0 || hidden.has(row.key)) continue;
		const workspace = list.workspaceOf(profile)?.organization;
		if (workspace !== undefined && workspace === here) continue;
		const conversation = conversationKey(workspace ?? profile, row.conversation);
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
	// Nobody knows whether these agents have the person's message (#4301).
	// Such a row waits in Work's list and can't be hidden, on this computer
	// or a server, unless its agent is stopped (`unconfirmedWaits`). One whose
	// own words wait unread counts as unread.
	const lost = new Map<ConversationKey, string | undefined>();
	const unreadToo = new Set<ConversationKey>();
	for (const row of rows) {
		const { profile } = row.source;
		const workspace = list.workspaceOf(profile)?.organization;
		// Two entries can reach one conversation, as above: it counts once.
		const conversation = conversationKey(workspace ?? profile, row.conversation);
		const id = partyAgentId(row);
		// This computer's unread words count through the team store, which leaves
		// out a muted conversation and can be ahead of the list: ask what it told.
		const local = profile === LOCAL_BACKEND_PROFILE || (workspace !== undefined && workspace === here);
		if (local ? id !== undefined && told.has(agentKey(LOCAL_BACKEND_PROFILE, id)) : row.unread > 0) unreadToo.add(conversation);
		// An agent the app lists, through either entry, counts under its id: once
		// with what it needs and what it told. It can run through an entry the
		// list doesn't read. Any other counts by its conversation, so two
		// servers' agents of one id count twice.
		const runs = id === undefined ? [] : agents.filter((agent) => agent.id === id);
		// Work's list pairs a conversation with the agent its own entry lists, and
		// only that row knows of a stop: read through another entry the row
		// waits as before, and the number with it.
		const own = runs.find((agent) => agentBackendProfileId(agent) === profile);
		if (!unconfirmedWaits(own && { session: sessionOfState(states[own.id]) }, row)) continue;
		const app = own !== undefined || runs.some((agent) => !listed.has(agentBackendProfileId(agent)));
		if (app || !lost.has(conversation)) lost.set(conversation, app ? id : undefined);
	}
	const unconfirmedFrom = [
		...new Set(
			[...lost].filter(([conversation]) => !unreadToo.has(conversation)).map(([conversation, id]) => id ?? String(conversation)),
		),
	].sort();
	const now = { channels: team.channels, agents: unread, unreadFrom, ...(unconfirmedFrom.length > 0 && { unconfirmedFrom }) };
	// The list changes with every delivery; a count that stays keeps its object.
	last = { inputs, counted: last && sameTeamUnread(last.counted, now) ? last.counted : now };
	return last.counted;
}

/** The team store has every local DM, including those beyond Work's first
 * page. Use its sequence and count together, even if the row is stale or
 * its agent is gone. A read changes the count without changing the mark. */
function visibleLocalUnread(
	team: TeamUnread,
	hidden: WorkListChoices["hidden"],
	attention: ReadonlySet<string>,
): TeamUnread {
	if (!team.personal) return team;
	// A local mark belongs to an agent row or a direct row without an
	// agent id. The personal client only lists agents the app still knows.
	const marks = new Set<string>();
	for (const [row, mark] of Object.entries(hidden)) {
		if (!row.startsWith(agentKey(LOCAL_BACKEND_PROFILE, "")) && !row.startsWith(`${LOCAL_BACKEND_PROFILE} `)) continue;
		if (!attention.has(row)) marks.add(hiddenMessage(mark));
	}
	if (!marks.size) return team;
	let agents = team.agents;
	const senders = new Set(team.teammateQuestions?.values());
	for (const [key, { unread, lastSeq, agentId }] of team.personal) {
		const needsPerson = agentId !== undefined && attention.has(agentKey(LOCAL_BACKEND_PROFILE, agentId));
		if (hiddenAt(marks, needsPerson, [conversationOf(key).conversation, lastSeq])) agents -= unread;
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

/** The local rail follows no backend's direct list. */
export function followLocalUnread(changed: () => void): () => void {
	// The same facts the needs-person map reads. Session metadata changes with
	// every output; while its exit capsules stay the same, the cached map and
	// so the number stay as they were.
	const stopApp = useStore.subscribe((state, previous) => {
		if (
			state.agents !== previous.agents ||
			state.hmuxSessionMetadata !== previous.hmuxSessionMetadata ||
			state.structuredAgentRuntimeTiers !== previous.structuredAgentRuntimeTiers
		) {
			changed();
		}
	});
	const stopAttention = useAgentAttention.subscribe((state, previous) => {
		if (
			state.displayStates !== previous.displayStates ||
			state.waitingSince !== previous.waitingSince ||
			state.waitingReviews !== previous.waitingReviews ||
			state.appWrites !== previous.appWrites ||
			state.recoveryWaits !== previous.recoveryWaits ||
			state.waitsForLead !== previous.waitsForLead ||
			state.restingAfterFailure !== previous.restingAfterFailure ||
			// Whether an agent that isn't running is stopped, at rest, or nobody
			// knows: a stopped one's unconfirmed message isn't counted.
			state.restingSince !== previous.restingSince ||
			state.recoveryUnknown !== previous.recoveryUnknown
		) {
			changed();
		}
	});
	const stopTeam = useTeamUnread.subscribe(changed);
	const stopChoices = useWorkListChoices.subscribe((state, previous) => {
		if (state.hidden !== previous.hidden) changed();
	});
	return () => {
		stopApp();
		stopAttention();
		stopTeam();
		stopChoices();
	};
}

/** Calls `changed` whenever a fact the number reads may have changed, until
 * the returned function is called. */
export function followWaitingCount(changed: () => void): () => void {
	// Hold the list here so the rail still counts when there is no tray.
	const stopWatch = watchDirectConversations();
	const stopLocal = followLocalUnread(changed);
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
		stopLocal();
		stopDirect();
		stopWatch();
		stopStarts();
	};
}
