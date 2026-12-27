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

/** Tells the person that a move they made did not happen, for as long as the
 *  first pane that stayed is in its Space: at that pane when this window shows
 *  it, otherwise with the window's own notices. It counts the panes that
 *  stayed. It says nothing for a pane that is gone, and nothing for a Chat pane
 *  whose draft is still on its way out of the Space on screen or into it: that
 *  Space shows the move and what to do about it. */
export function tellPaneMoveFailed(
	items: readonly DesktopPaneMoveItem[],
): void {
	const shown = shownSpaceId();
	const onTheirWay = shown
		? pendingAgentChatDraftMoves(useStore.getState().chatDraftMoves, shown)
		: [];
	const stayed = items.filter(
		({ panelId, fromDesktopId }) =>
			isDurablePaneOwned({ desktopId: fromDesktopId, panelId }) &&
			!onTheirWay.some(({ transfer }) => transfer.source.paneId === panelId),
	);
	const pane = stayed[0];
	if (!pane) return;
	takeBack(pane.panelId);
	said.set(pane.panelId, {
		toast: showErrorToast(
			stayed.length > 1
				? t("workspace.paneMove.failedMany")
				: t("workspace.paneMove.failed"),
			{ paneId: pane.panelId },
		),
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
