import { useEffect, useMemo } from "react";
import type { AgentRuntimeLaunchSelectionView } from "@/lib/agents/agentRuntimeLaunchSelection";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import { approvedPlanPermission } from "@/lib/agents/chat/planApprovalPermission";

/** The approval each conversation's selection followed last, while a surface
 * of this window shows the conversation: its pane and Work's box both watch,
 * and one of them moves the selection (#4171). */
const followed = new Map<string, { surfaces: number; approvalItemId?: string }>();

/** Claude leaves plan mode for the rest of its process once a plan is
 * approved. Move the Agent's selection to the mode Claude continues in, so
 * the picker and the next launch match the live process. The change goes
 * through the selection's own control; while the turn runs it waits as a
 * pending settings change like any other mid-turn edit. */
export function useApprovedPlanPermissionSelection(
	session: AgentChatSessionView,
	launch: AgentRuntimeLaunchSelectionView | undefined,
): void {
	const rows = session.page?.rows;
	const turnActive = session.activeTurn !== undefined;
	const approved = useMemo(
		() => (rows ? approvedPlanPermission(rows, { turnActive }) : null),
		[rows, turnActive],
	);
	const conversation = JSON.stringify(session.draftIdentity);
	useEffect(() => {
		const entry = followed.get(conversation) ?? { surfaces: 0 };
		entry.surfaces += 1;
		followed.set(conversation, entry);
		return () => {
			entry.surfaces -= 1;
			if (entry.surfaces === 0) followed.delete(conversation);
		};
	}, [conversation]);
	const ready =
		launch?.loaded === true &&
		launch.permissionMode === "plan" &&
		launch.pending === undefined &&
		!launch.switching;
	const switchSelection = launch?.switchSelection;
	const selectionRevision = launch?.selectionRevision;
	const conversationId = launch?.conversationId;
	useEffect(() => {
		if (!approved || !ready || !switchSelection) return;
		const entry = followed.get(conversation);
		if (!entry || entry.approvalItemId === approved.approvalItemId) return;
		entry.approvalItemId = approved.approvalItemId;
		const { permissionMode } = approved;
		void switchSelection(
			(source) =>
				source.permissionMode === "plan"
					? { ...source, permissionMode }
					: source,
			{
				...(selectionRevision !== undefined
					? { expectedSourceRevision: selectionRevision }
					: {}),
				...(conversationId !== undefined
					? { expectedConversationId: conversationId }
					: {}),
			},
		);
	}, [
		approved,
		conversation,
		ready,
		switchSelection,
		selectionRevision,
		conversationId,
	]);
}
