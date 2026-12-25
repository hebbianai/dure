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

/** How long a commit waits for the saved layouts to show the move, and how
 * often it looks. The turn at the store before it has waited two seconds. */
const SAVED_MOVE_WAIT_MS = 10_000;
const SAVED_MOVE_LOOK_MS = 50;

/**
 * Whether the saved layouts show the pane in the destination Space. Waits
 * while they still show it in the source Space, and no longer than
 * SAVED_MOVE_WAIT_MS.
 *
 * When another window moved the pane, it saved the layout before it asked for
 * the commit, but this window's turn at the store goes ahead after two seconds
 * without the newest write (durableWriteNumbers). On a busy machine the save
 * has shown later than that, and a commit that read the layout from before
 * the move refused it, which left the move pending in both windows until
 * someone checked it (#3635).
 */
async function savedLayoutsShowMove(
	transfer: AgentChatDraftTransfer,
): Promise<boolean> {
	const holds = (layouts: Record<string, unknown> | undefined, id: string) =>
		panelsFromLayout(layouts?.[id]).some(
			(panel) => panel.id === transfer.source.paneId,
		);
	const where = (
		saved: { state?: { layouts?: Record<string, unknown> } } | null,
	) => {
		const layouts = saved?.state?.layouts;
		if (holds(layouts, transfer.source.desktopId)) return "source";
		return holds(layouts, transfer.destination.desktopId)
			? "destination"
			: "neither";
	};
	const deadline = Date.now() + SAVED_MOVE_WAIT_MS;
	for (;;) {
		const at = await durableAppStorage.query(DURABLE_APP_STORE_NAME, where);
		if (at !== "source" || Date.now() >= deadline) return at === "destination";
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
