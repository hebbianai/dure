import type { AgentChatDraftRecoveryRequest } from "./agentChatDraftTypes";

export type {
	AgentChatDraftRecoveryIntent,
	AgentChatDraftRecoveryRequest,
} from "./agentChatDraftTypes";

import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import { DURABLE_APP_STORE_NAME } from "@/lib/persistence/durableAppStoreName";
import { enqueuePaneMove } from "@/lib/workspace/pane/paneMoveQueue";
import {
	AgentSessionWindowClosedError,
	requestAgentSessionDraftMove,
	requestAgentSessionDraftRecovery,
} from "@/lib/workspace/window/agentSessionWindowCommand";
import { revalidateMountedPaneWindow } from "@/lib/workspace/window/mountedPaneWindow";
import { revalidateMountedWorkspaceWindow } from "@/lib/workspace/window/mountedWorkspaceWindow";
import { durableAppStorage, useStore } from "@/store";
import {
	type AgentChatDraftMoveReceipt,
	type AgentChatDraftTransfer,
	pendingAgentChatDraftMoves,
	sameDraftTransfer,
} from "./agentChatDraftMove";
import {
	agentChatDraftStaysWith,
	endAgentChatDraftMoveWithoutSource,
	savedAgentChatPaneSpace,
} from "./agentChatDraftMoveRuntime";

/** Ends a move in the window the draft came from, once the window it was sent
 * to has closed: nothing there can finish the move or undo it, and the copy it
 * held went with it. The newest saved layouts say where the pane is, because
 * this window may not have shown yet what the closed window saved. The draft
 * stays in this window unless its pane went out of this window's reach
 * (`agentChatDraftStaysWith`): then it is dropped here and the pane is marked
 * as departed. Returns nothing when this window no longer holds the move as
 * its source, and when the saved layouts cannot be read: that move waits to
 * be checked. */
export async function endAgentChatDraftMoveWithoutDestination(
	transfer: AgentChatDraftTransfer,
): Promise<AgentChatDraftMoveReceipt | undefined> {
	const held = () => {
		const move =
			useStore.getState().chatDraftMoves[transfer.target.identity.agentId];
		return (
			move?.role === "source" && sameDraftTransfer(move.transfer, transfer)
		);
	};
	if (!held()) return undefined;
	const at = await durableAppStorage
		.read(DURABLE_APP_STORE_NAME, savedAgentChatPaneSpace(transfer))
		.catch(() => undefined);
	if (!at || !held()) return undefined;
	const left =
		at === "destination" &&
		!agentChatDraftStaysWith(
			transfer.source.windowLabel,
			transfer.destination.desktopId,
		);
	const receipt: AgentChatDraftMoveReceipt = {
		kind: "draft_move",
		id: transfer.id,
		digest: transfer.digest,
		status: left ? "committed" : "aborted",
	};
	useStore
		.getState()
		.applyChatDraftMove({ action: "release", transfer, receipt });
	return receipt;
}

/** Explicit recovery uses the retained transfer identity and never repeats a
 * layout mutation. The source queue also serializes against the original move.
 * When the other window of the move has closed, there is nobody to ask: the
 * move ends in this window (#3635). */
export function recoverAgentChatDraftMove(
	request: AgentChatDraftRecoveryRequest,
): Promise<AgentChatDraftMoveReceipt> {
	if (getCurrentWebviewWindow().label !== request.transfer.source.windowLabel)
		return requestAgentSessionDraftRecovery(request).catch((error) => {
			if (!(error instanceof AgentSessionWindowClosedError)) throw error;
			return endAgentChatDraftMoveWithoutSource(request.transfer);
		});
	return enqueuePaneMove(async () => {
		const { transfer } = request;
		revalidateMountedWorkspaceWindow(transfer.source);
		const move =
			useStore.getState().chatDraftMoves[transfer.target.identity.agentId];
		if (
			!move ||
			!sameDraftTransfer(move.transfer, transfer) ||
			(move.role !== "source" && move.role !== "departed")
		)
			throw new Error("The source draft transfer changed.");
		let receipt: AgentChatDraftMoveReceipt;
		try {
			if (request.intent === "cancel" && move.role === "source") {
				revalidateMountedPaneWindow(transfer.source);
				receipt = await requestAgentSessionDraftMove({
					step: "abort",
					transfer,
				});
			} else {
				receipt = await requestAgentSessionDraftMove({
					step: "status",
					transfer,
				});
				if (
					receipt.status === "moved" ||
					(receipt.status === "staged" && move.layoutCommitted)
				) {
					await durableAppStorage.flush();
					receipt = await requestAgentSessionDraftMove({
						step: "commit",
						transfer,
					});
				}
			}
		} catch (error) {
			const ended =
				error instanceof AgentSessionWindowClosedError &&
				(await endAgentChatDraftMoveWithoutDestination(transfer));
			if (!ended) throw error;
			return ended;
		}
		if (receipt.status === "aborted")
			revalidateMountedPaneWindow(transfer.source);
		if (
			move.role === "source" &&
			(receipt.status === "committed" || receipt.status === "aborted")
		)
			useStore
				.getState()
				.applyChatDraftMove({ action: "release", transfer, receipt });
		return receipt;
	});
}

/** Asks for every draft still arriving in a Space to be confirmed, the way
 * "Check move" does, so that its pane can move on: a move begun over an
 * unconfirmed draft is refused. Any answer will do; a draft whose pane has not
 * left the other window answers "staged" and holds nothing back. Rejects when
 * a draft cannot be asked about or confirmed: its pane may be one this window
 * has not shown yet, so the caller moves nothing. It runs before a pane move,
 * never inside one: the window the draft came from can be waiting on this
 * window's move queue. */
export async function confirmArrivingAgentChatDrafts(
	desktopId: string,
): Promise<void> {
	const arriving = pendingAgentChatDraftMoves(
		useStore.getState().chatDraftMoves,
		desktopId,
	).filter((move) => move.role === "destination");
	for (const { transfer } of arriving)
		await recoverAgentChatDraftMove({ transfer, intent: "finish" });
}
