import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { isAgentPinned } from "@/lib/agents/agentPin";
import { readNeedsPerson } from "@/lib/agents/needsPersonFacts";
import { agentRelationsOfState } from "@/lib/agents/relations/agentRelationFacts";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { workConversationList, type WorkConversationRow } from "@/lib/work/conversationList";
import { changeWorkRow } from "@/lib/work/workListActions";
import { workListAgents } from "@/lib/work/workListAgents";
import { selectWorkRow, workIdentity } from "@/lib/work/workIdentity";
import { useWorkListChoices } from "@/lib/work/workListStore";
import { rowChoices, sectionName } from "@/lib/work/workSections";
import { durableAppStorage, useStore } from "@/store";

function currentRows() {
	if (!useStore.persist.hasHydrated() || !useWorkListChoices.persist.hasHydrated()) {
		throw new Error("Work is still loading. Try again when the list opens.");
	}
	const state = useStore.getState();
	const listed = workListAgents(
		state.agents, agentRelationsOfState(state), readNeedsPerson(),
		useAgentAttention.getState().displayStates, undefined, state.pinnedPanes,
	);
	return workConversationList(listed, directConversations().getState().rows).every;
}

function describe(row: WorkConversationRow) {
	const { section, hidden, markedUnread } = rowChoices(row, useWorkListChoices.getState());
	const identity = workIdentity(row);
	const pinned = !!identity.profile && !!identity.agentId &&
		isAgentPinned(useStore.getState().pinnedPanes, identity.profile, identity.agentId);
	return { ...identity, section, hidden, pinned, unread: markedUnread || (row.direct?.unread ?? 0) > 0 };
}

export async function workListCommand(
	params: Record<string, unknown>,
	readRows: () => readonly WorkConversationRow[] = currentRows,
) {
	const { schemaVersion, operation, profile, id } = params;
	if (schemaVersion !== 1 || (profile !== undefined && (typeof profile !== "string" || !profile.trim()))) {
		throw new Error("Expected a Work list request and a valid backend profile.");
	}
	const source = readRows();
	const rows = profile === undefined ? source : source.filter((row) => workIdentity(row).profile === profile);
	if (operation === "list") return { schemaVersion, operation, rows: rows.map(describe) };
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
	const latest = readRows().find((each) => each.key === row.key) ?? row;
	return { schemaVersion, operation, rows: [describe(latest)] };
}
