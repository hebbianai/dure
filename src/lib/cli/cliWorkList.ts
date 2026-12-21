import { isAgentPinned } from "@/lib/agents/agentPin";
import type { ListAgent, WorkConversationList, WorkConversationRow } from "@/lib/work/conversationList";
import { changeWorkRow } from "@/lib/work/workListActions";
import { selectWorkRow, workIdentity } from "@/lib/work/workIdentity";
import { useWorkListChoices } from "@/lib/work/workListStore";
import { readWorkConversationList, readWorkRowName } from "@/lib/work/workRows";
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
	// Every input the screen's list has (`useWorkConversations`), so both
	// stand in one order.
	return readWorkConversationList();
}

/** The longest name a row says; the list cuts a longer one where it ends. */
const NAME_CHARACTERS = 120;

/** What the list calls the row (`useRowName`), as text for one line of a
 * terminal: a control character in it is a space. */
function rowName(row: WorkListRow): string | undefined {
	const name = readWorkRowName(row);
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
		const { projects } = useStore.getState();
		const placed = placedWorkRows(readList(), useWorkListChoices.getState(), (row) =>
			repositoryProject(projects, row.agent?.app?.projectId));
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
