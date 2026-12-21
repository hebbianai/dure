import { agentsActivityAt } from "@/lib/agents/agentActivityTimes";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { isAgentPinned } from "@/lib/agents/agentPin";
import { agentTitle } from "@/lib/agents/agentTitle";
import { readNeedsPerson } from "@/lib/agents/needsPersonFacts";
import { agentRelationsOfState } from "@/lib/agents/relations/agentRelationFacts";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import {
	type ListAgent,
	type WorkConversationList,
	type WorkConversationRow,
	workConversationList,
	workRowName,
} from "@/lib/work/conversationList";
import { changeWorkRow } from "@/lib/work/workListActions";
import { workListAgents } from "@/lib/work/workListAgents";
import { pinnedWorkRows, selectWorkRow, workIdentity } from "@/lib/work/workIdentity";
import { useWorkListChoices } from "@/lib/work/workListStore";
import { startedRowKey, useWorkNewStore } from "@/lib/work/workNewStore";
import { placedWorkRows, repositoryProject, rowChoices, sectionName, type WorkRowPlace } from "@/lib/work/workSections";
import { durableAppStorage, useStore } from "@/store";
import type { Agent } from "@/types";

/** The list as the command reads it: its rows, and those it leaves out. */
type WorkList = Pick<WorkConversationList<ListAgent & { app?: Agent }>, "rows" | "every">;
type WorkListRow = WorkList["every"][number];

function currentList() {
	if (!useStore.persist.hasHydrated() || !useWorkListChoices.persist.hasHydrated()) {
		throw new Error("Work is still loading. Try again when the list opens.");
	}
	const state = useStore.getState();
	// Every input the screen's list has (`useWorkConversations`), so both
	// stand in one order.
	const listed = workListAgents(
		state.agents,
		agentRelationsOfState(state),
		readNeedsPerson(),
		useAgentAttention.getState().displayStates,
		agentsActivityAt(state.agents, state.sessionActivity),
	);
	return workConversationList(listed, directConversations().getState().rows, startedRowKey(useWorkNewStore.getState()));
}

/** The longest name a row says; the list cuts a longer one where it ends. */
const NAME_CHARACTERS = 120;

/** What the list calls the row (`useRowName`), as text for one line of a
 * terminal: a control character in it is a space. */
function rowName(row: WorkListRow): string | undefined {
	const app = row.agent?.app;
	const name = workRowName(row, app && agentTitle(app, useStore.getState()));
	const shown = [...name]
		.map((character) => ((character.codePointAt(0) ?? 0) < 32 || character === "\u007f" ? " " : character))
		.join("")
		.trim();
	return [...shown].slice(0, NAME_CHARACTERS).join("") || undefined;
}

/** `place` is where the row stands in the list; a list says it. */
function describe(row: WorkListRow, place?: WorkRowPlace) {
	const { section, hidden, markedUnread } = rowChoices(row, useWorkListChoices.getState());
	const identity = workIdentity(row);
	const pinned = !!identity.profile && !!identity.agentId &&
		isAgentPinned(useStore.getState().pinnedPanes, identity.profile, identity.agentId);
	const name = rowName(row);
	return {
		...identity, ...(name ? { name } : {}), section, hidden, pinned, unread: markedUnread || (row.direct?.unread ?? 0) > 0,
		...(place ? { place } : {}),
	};
}

export async function workListCommand(
	params: Record<string, unknown>,
	readList: () => WorkList = currentList,
) {
	const { schemaVersion, operation, profile, id } = params;
	if (schemaVersion !== 1 || (profile !== undefined && (typeof profile !== "string" || !profile.trim()))) {
		throw new Error("Expected a Work list request and a valid backend profile.");
	}
	const of = (row: WorkConversationRow) => profile === undefined || workIdentity(row).profile === profile;
	if (operation === "list") {
		// The list's own groups, in its order (`organizeWorkRows`).
		const { projects, pinnedPanes } = useStore.getState();
		const placed = placedWorkRows(
			readList(),
			useWorkListChoices.getState(),
			(row) => repositoryProject(projects, row.agent?.app?.projectId),
			pinnedWorkRows(pinnedPanes),
		);
		return { schemaVersion, operation, rows: placed.filter(({ row }) => of(row)).map(({ row, place }) => describe(row, place)) };
	}
	const rows = readList().every.filter(of);
	if (typeof id !== "string" || !id.trim()) throw new Error("A conversation or agent ID is required.");
	const row = selectWorkRow(rows, id);
	if (operation === "pin" || operation === "unpin") {
		const target = workIdentity(row);
		if (!target.agentId || !target.profile) throw new Error("The conversation has no agent to pin.");
		useStore.getState().setAgentPinned(target.profile, target.agentId, operation === "pin");
		await durableAppStorage.flush();
	} else if (operation === "move") {
		const section = sectionName(params.section);
		if (!section) throw new Error("Enter a section name of 1 to 80 characters.");
		await changeWorkRow(row, { operation, section });
	} else if (operation === "hide" || operation === "restore" || operation === "ungroup" || operation === "read" || operation === "unread") {
		await changeWorkRow(row, { operation });
	} else if (operation !== "get") {
		throw new Error("Unknown Work list action.");
	}
	// Return the current observation, including any new message that arrived
	// while a read mark or preference was being saved.
	const latest = readList().every.find((each) => each.key === row.key) ?? row;
	return { schemaVersion, operation, rows: [describe(latest)] };
}
