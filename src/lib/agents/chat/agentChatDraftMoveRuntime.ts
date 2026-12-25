import { recoverCurrentDurableStoreProjection } from "@/lib/persistence/currentDurableProjectionRecovery";
import { DURABLE_APP_STORE_NAME } from "@/lib/persistence/durableAppStoreName";
import { panelsFromLayout } from "@/lib/workspace/layout/layoutLifecycle";
import {
	isDurablePaneOwned,
	isMountedPaneOwned,
} from "@/lib/workspace/pane/paneOwnership";
import { revalidateMountedWorkspaceWindow } from "@/lib/workspace/window/mountedWorkspaceWindow";
import { durableAppStorage, useStore } from "@/store";
import { revalidateAgentChatDraftTarget } from "./agentChatDraftInput";
import type {
	AgentChatDraftMoveReceipt,
	AgentChatDraftTransfer,
} from "./agentChatDraftMove";
import {
	type AgentChatDraftMoveRequest,
	draftTransferDigest,
} from "./agentChatDraftMoveRequest";

/** How long a destination looks for the layout its source saved. The source
 * waits two minutes for the answer; a save that has not shown in this time
 * will not, and the move is left for the person to check. */
const SAVED_MOVE_WAIT_MS = 30_000;
const SAVED_MOVE_LOOK_MS = 50;

/**
 * Waits until the saved layouts hold the pane in the destination Space and no
 * longer in the source Space. Resolves false when they do not in time.
 *
 * The source saves the moved layout before it asks for the commit, but this
 * window's turn at the store goes ahead after two seconds without the newest
 * write (durableWriteNumbers). On a busy machine the save has shown later than
 * that, and a commit that read the layout from before the move refused it,
 * which left the move pending in both windows until someone checked it (#3635).
 */
async function savedLayoutsShowMove(
	transfer: AgentChatDraftTransfer,
): Promise<boolean> {
	const holds = (layouts: Record<string, unknown> | undefined, id: string) =>
		panelsFromLayout(layouts?.[id]).some(
			(panel) => panel.id === transfer.source.paneId,
		);
	const moved = (
		saved: { state: { layouts?: Record<string, unknown> } } | null,
	) =>
		holds(saved?.state.layouts, transfer.destination.desktopId) &&
		!holds(saved?.state.layouts, transfer.source.desktopId);
	const deadline = Date.now() + SAVED_MOVE_WAIT_MS;
	for (;;) {
		if (await durableAppStorage.query(DURABLE_APP_STORE_NAME, moved))
			return true;
		if (Date.now() >= deadline) return false;
		await new Promise<void>((resolve) =>
			setTimeout(resolve, SAVED_MOVE_LOOK_MS),
		);
	}
}

export async function executeAgentChatDraftMove(
	request: AgentChatDraftMoveRequest,
): Promise<AgentChatDraftMoveReceipt> {
	const { transfer } = request;
	const destination = {
		desktopId: transfer.destination.desktopId,
		panelId: transfer.source.paneId,
	};
	revalidateMountedWorkspaceWindow(transfer.destination);
	if (request.step === "stage") {
		if (
			(await draftTransferDigest(transfer, request.drafts)) !== transfer.digest
		)
			throw new Error("The chat draft snapshot changed in transit.");
		revalidateMountedWorkspaceWindow(transfer.destination);
		revalidateAgentChatDraftTarget(transfer.target);
		useStore
			.getState()
			.applyChatDraftMove({ action: "stage", packet: request });
	} else if (request.step === "commit") {
		// A staged copy is inert. Only the explicit source commit plus the
		// existing durable layout may make it editable in this window.
		if (
			useStore.getState().chatDraftMoveReceipts[transfer.id]?.status !==
			"committed"
		) {
			const reconcile = async () => {
				const recovered = await recoverCurrentDurableStoreProjection({
					forceProjection: true,
					requiredProjectionDesktopId: destination.desktopId,
				});
				if (!recovered)
					throw new Error("The moved pane has not been reconciled.");
			};
			const owned = () =>
				isMountedPaneOwned(destination) &&
				!isDurablePaneOwned({
					desktopId: transfer.source.desktopId,
					panelId: transfer.source.paneId,
				});
			await durableAppStorage.flush();
			await reconcile();
			if (!owned() && (await savedLayoutsShowMove(transfer))) await reconcile();
			revalidateMountedWorkspaceWindow(transfer.destination);
			revalidateAgentChatDraftTarget(transfer.target, destination);
			if (!owned())
				throw new Error("The draft destination does not own the moved pane.");
			useStore.getState().applyChatDraftMove({ action: "commit", transfer });
		}
	} else if (request.step === "abort") {
		useStore.getState().applyChatDraftMove({ action: "abort", transfer });
	}
	const receipt = useStore.getState().chatDraftMoveReceipts[transfer.id];
	if (!receipt || receipt.digest !== transfer.digest)
		throw new Error("The chat draft transfer has no matching receipt.");
	return receipt;
}
