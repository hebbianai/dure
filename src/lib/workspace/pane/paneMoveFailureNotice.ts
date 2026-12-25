import { pendingAgentChatDraftMoves } from "@/lib/agents/chat/agentChatDraftMove";
import { t } from "@/lib/i18n";
import { dismissToast, showErrorToast } from "@/lib/toast";
import type { DesktopPaneMoveItem } from "@/lib/workspace/desktop/desktopPaneMove";
import { shownSpaceId } from "@/lib/workspace/pane/paneCommandSpace";
import { isDurablePaneOwned } from "@/lib/workspace/pane/paneOwnership";
import { useStore } from "@/store";

/** What was last said, by pane, with the Space that pane stayed in. It is kept
 *  until the pane leaves that Space. */
const said = new Map<string, { toast: number; desktopId: string }>();
let stopWatching: (() => void) | undefined;

function takeBack(panelId: string): void {
	const notice = said.get(panelId);
	if (!notice) return;
	dismissToast(notice.toast);
	said.delete(panelId);
	if (said.size > 0) return;
	stopWatching?.();
	stopWatching = undefined;
}

/** Tells the person that a move they made did not happen, at the first pane
 *  that stayed, for as long as that pane stays in its Space. It says nothing
 *  for a pane that is gone, and nothing for a Chat pane on screen whose draft
 *  is still on its way: its Space shows that move and what to do about it. */
export function tellPaneMoveFailed(
	items: readonly DesktopPaneMoveItem[],
): void {
	const { chatDraftMoves } = useStore.getState();
	const shown = shownSpaceId();
	const pane = items.find(
		({ panelId, fromDesktopId }) =>
			isDurablePaneOwned({ desktopId: fromDesktopId, panelId }) &&
			!(
				fromDesktopId === shown &&
				pendingAgentChatDraftMoves(chatDraftMoves, fromDesktopId).some(
					({ transfer }) => transfer.source.paneId === panelId,
				)
			),
	);
	if (!pane) return;
	takeBack(pane.panelId);
	said.set(pane.panelId, {
		toast: showErrorToast(t("workspace.paneMove.failed"), {
			paneId: pane.panelId,
		}),
		desktopId: pane.fromDesktopId,
	});
	// A pane that moved or closed after all is no longer where this says.
	stopWatching ??= useStore.subscribe((state, before) => {
		if (state.layouts === before.layouts && state.spaces === before.spaces)
			return;
		for (const [panelId, { desktopId }] of said) {
			if (!isDurablePaneOwned({ desktopId, panelId })) takeBack(panelId);
		}
	});
}
