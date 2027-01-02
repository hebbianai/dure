import type { AgentPinPosition } from "@/lib/agents/agentPin";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { shareReadMark } from "@/lib/team/readMarkSharing";
import type { WorkConversationRow } from "@/lib/work/conversationList";
import { useWorkListChoices, workListStorage } from "@/lib/work/workListStore";
import { changeRow, rowChoices, type WorkListChange } from "@/lib/work/workSections";
import { useStore } from "@/store";

/** Pins or unpins a Work row's agent on its backend. */
export function pinWorkRow(row: WorkConversationRow, pinned: boolean): void {
	if (row.agent) {
		useStore.getState().setAgentPinned(row.agent.profile, row.agent.id, pinned);
	}
}

/** Places `row`'s agent pin before or after `target`'s, pinning `row` if needed. */
export function placeWorkRowPin(
	row: WorkConversationRow,
	target: WorkConversationRow,
	position: AgentPinPosition,
): void {
	if (!row.agent || !target.agent) return;
	useStore.getState().placeAgentPin(row.agent.profile, row.agent.id, {
		profile: target.agent.profile,
		agentId: target.agent.id,
		position,
	});
}

/** Opening a row clears its own reminder. The timeline still owns what was
 * actually visible and how far to advance the backend read mark. */
export function clearWorkReminder(row: WorkConversationRow): void {
	const state = useWorkListChoices.getState();
	if (rowChoices(row, state).markedUnread) {
		useWorkListChoices.setState(changeRow(state, row, { operation: "read" }));
	}
}

/** The row menu and the connected client's commands act on the same row.
 * Mark read advances the host through the message that was on screen.
 * Mark unread is a personal reminder and never moves a host cursor back. */
export async function changeWorkRow(row: WorkConversationRow, change: WorkListChange): Promise<void> {
	const { direct } = row;
	if (change.operation === "read" || change.operation === "unread") {
		if (!direct) throw new Error("This agent has no messages in Work yet.");
		if (change.operation === "read" && direct.lastReadSeq < direct.newest.seq) {
			const { conversation, source: { profile }, newest: { seq } } = direct;
			const list = directConversations();
			const workspace = list.workspaceOf(profile);
			if (!workspace) throw new Error("Reconnect to this conversation to mark it read.");
			const { client, organization } = workspace;
			const answer = await client.command(organization, { do: "mark_read", conversation, seq });
			if (!("reply" in answer) || answer.reply !== "done") throw new Error("Could not mark the conversation read.");
			list.heardReadMark(profile, conversation, seq);
			shareReadMark({ organization, conversation, seq });
		}
	}
	useWorkListChoices.setState((choices) => changeRow(choices, row, change));
	await workListStorage.flush();
}
