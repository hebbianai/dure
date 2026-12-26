import { recoverCurrentDurableStoreProjection } from "@/lib/persistence/currentDurableProjectionRecovery";
import { DURABLE_APP_STORE_NAME } from "@/lib/persistence/durableAppStoreName";
import { panelsFromLayout } from "@/lib/workspace/layout/layoutLifecycle";
import {
	isDurablePaneOwned,
	isMountedPaneOwned,
} from "@/lib/workspace/pane/paneOwnership";
import { revalidateMountedWorkspaceWindow } from "@/lib/workspace/window/mountedWorkspaceWindow";
import { spaceWindowAccepts } from "@/lib/workspace/window/windowLabel";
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

/** A reader of the saved store that names the Space of a move whose saved
 * layout holds the pane. The saved layouts can be ahead of the ones a window
 * shows. One reader serves every look of a wait (`durableAppStorage.query`
 * keeps its answer by reader). */
export function savedAgentChatPaneSpace(transfer: AgentChatDraftTransfer) {
	const holds = (layouts: Record<string, unknown> | undefined, id: string) =>
		panelsFromLayout(layouts?.[id]).some(
			(panel) => panel.id === transfer.source.paneId,
		);
	return (
		saved: { state?: { layouts?: Record<string, unknown> } } | null,
	): "source" | "destination" | "neither" => {
		const layouts = saved?.state?.layouts;
		if (holds(layouts, transfer.source.desktopId)) return "source";
		return holds(layouts, transfer.destination.desktopId)
			? "destination"
			: "neither";
	};
}

/** Whether a window keeps the words of a move whose other window has closed,
 * for a pane that is in this Space: it does where it can show the Space. A
 * popout Space lives only in a window of its own, and words kept in another
 * window would refuse the pane when it comes to that window later. A Space
 * that the window does not list is not known to be out of its reach. */
export function agentChatDraftStaysWith(
	windowLabel: string,
	desktopId: string,
): boolean {
	const space = useStore.getState().spaces.find(({ id }) => id === desktopId);
	return !space || spaceWindowAccepts(space, windowLabel);
}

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
	const where = savedAgentChatPaneSpace(transfer);
	const deadline = Date.now() + SAVED_MOVE_WAIT_MS;
	for (;;) {
		const at = await durableAppStorage.query(DURABLE_APP_STORE_NAME, where);
		if (at !== "source" || Date.now() >= deadline) return at === "destination";
		await new Promise<void>((resolve) =>
			setTimeout(resolve, SAVED_MOVE_LOOK_MS),
		);
	}
}

/** Whether the moved pane is this window's now: shown in the destination Space
 * and no longer saved in the source Space. Reads the store again first, and
 * once more when the saved layouts show a move this window's read missed. */
async function movedPaneArrived(
	transfer: AgentChatDraftTransfer,
): Promise<boolean> {
	const reconcile = async () => {
		const recovered = await recoverCurrentDurableStoreProjection({
			forceProjection: true,
			requiredProjectionDesktopId: transfer.destination.desktopId,
		});
		if (!recovered) throw new Error("The moved pane has not been reconciled.");
	};
	const owned = () =>
		isMountedPaneOwned({
			desktopId: transfer.destination.desktopId,
			panelId: transfer.source.paneId,
		}) &&
		!isDurablePaneOwned({
			desktopId: transfer.source.desktopId,
			panelId: transfer.source.paneId,
		});
	await durableAppStorage.flush();
	await reconcile();
	if (!owned() && (await savedLayoutsShowMove(transfer))) await reconcile();
	return owned();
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
			const arrived = await movedPaneArrived(transfer);
			revalidateMountedWorkspaceWindow(transfer.destination);
			revalidateAgentChatDraftTarget(transfer.target, destination);
			if (!arrived)
				throw new Error("The draft destination does not own the moved pane.");
			useStore.getState().applyChatDraftMove({ action: "commit", transfer });
		}
	} else if (request.step === "abort") {
		useStore.getState().applyChatDraftMove({ action: "abort", transfer });
	}
	return recordedReceipt(transfer);
}

/** Whether the chat here is still the one a draft was written for. */
function sameAgentChat(transfer: AgentChatDraftTransfer): boolean {
	try {
		revalidateAgentChatDraftTarget(transfer.target);
		return true;
	} catch {
		return false;
	}
}

/** What this window recorded for a transfer. */
function recordedReceipt(
	transfer: AgentChatDraftTransfer,
): AgentChatDraftMoveReceipt {
	const receipt = useStore.getState().chatDraftMoveReceipts[transfer.id];
	if (!receipt || receipt.digest !== transfer.digest)
		throw new Error("The chat draft transfer has no matching receipt.");
	return receipt;
}

/** Ends a move in the window the draft was sent to, once the window it came
 * from has closed: that window can no longer commit the move or take the
 * draft back, and its own copy went with it, so the copy here is the only
 * one. A pane that arrived takes the ordinary commit, which waits until this
 * window shows it. A pane that did not arrive, whether it stayed or is in
 * neither Space, leaves the copy as this window's draft when this window can
 * show the Space it came from and the chat is still the one the words were
 * written for: they wait here for the pane. Otherwise the copy is dropped
 * (`agentChatDraftStaysWith`). A copy whose drop this window had already
 * recorded is not dropped: that move stays to be checked. */
export async function endAgentChatDraftMoveWithoutSource(
	transfer: AgentChatDraftTransfer,
): Promise<AgentChatDraftMoveReceipt> {
	revalidateMountedWorkspaceWindow(transfer.destination);
	const stayed =
		!(await movedPaneArrived(transfer)) &&
		!isDurablePaneOwned({
			desktopId: transfer.destination.desktopId,
			panelId: transfer.source.paneId,
		});
	if (!stayed) return executeAgentChatDraftMove({ step: "commit", transfer });
	const kept =
		agentChatDraftStaysWith(
			transfer.destination.windowLabel,
			transfer.source.desktopId,
		) && sameAgentChat(transfer);
	useStore
		.getState()
		.applyChatDraftMove({ action: kept ? "commit" : "abort", transfer });
	return recordedReceipt(transfer);
}
