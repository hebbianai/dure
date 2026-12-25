import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import type {
	DesktopPaneMoveItem,
	MovePanelsToDesktopReceipt,
} from "@/lib/workspace/desktop/desktopPaneMove";
import { isMountedPaneOwned } from "@/lib/workspace/pane/paneOwnership";
import { requestAgentSessionDraftMove } from "@/lib/workspace/window/agentSessionWindowCommand";
import {
	resolveMountedPaneWindow,
	revalidateMountedPaneWindow,
} from "@/lib/workspace/window/mountedPaneWindow";
import type { MountedWorkspaceWindow } from "@/lib/workspace/window/mountedWindowIdentity";
import {
	resolveMountedWorkspaceWindow,
	resolveReadyWorkspaceWindow,
	waitForMountedWorkspaceWindow,
} from "@/lib/workspace/window/mountedWorkspaceWindow";
import { durableAppStorage, useStore } from "@/store";
import {
	agentForChatPane,
	prepareAgentChatDraftTarget,
	revalidateAgentChatDraftTarget,
} from "./agentChatDraftInput";
import type {
	AgentChatDraftPacket,
	AgentChatDraftTransfer,
} from "./agentChatDraftMove";
import {
	draftTransferDigest,
	parseAgentChatDraftMoveRequest,
} from "./agentChatDraftMoveRequest";

/** How long a move waits for a window it has just opened: to load its page and
 * show its Space, then for every window to say which panes it shows, then for
 * the new one to answer once more. Open windows get five seconds and one
 * question of half a second; on a busy machine a new one needs longer, and the
 * move failed with its pane left where it was and an empty window beside it
 * (#3635). */
const NEW_WINDOW_WAIT_MS = 30_000;

/** What is left of that limit. A question gets half a second at the least, as
 * for an open window. */
function leftUntil(deadline: number) {
	return Math.max(500, deadline - Date.now());
}

/** Called inside the existing pane move queue. The destination stores an inert
 * copy before the synchronous layout commit; source bytes survive until its
 * exact committed receipt. There is no automatic mutation retry. */
export async function withAgentChatDraftMoves(
	items: readonly DesktopPaneMoveItem[],
	targetDesktopId: string,
	commit: (
		transfers: readonly AgentChatDraftTransfer[],
	) => MovePanelsToDesktopReceipt | Promise<MovePanelsToDesktopReceipt>,
	options: {
		newWindowLabel?: string;
		destination?: MountedWorkspaceWindow;
	} = {},
): Promise<MovePanelsToDesktopReceipt> {
	const targets = items.flatMap((item) => {
		if (item.fromDesktopId === targetDesktopId) return [];
		const agent = agentForChatPane({
			desktopId: item.fromDesktopId,
			panelId: item.panelId,
		});
		return agent ? [{ item, target: prepareAgentChatDraftTarget(agent) }] : [];
	});
	if (!targets.length) return commit([]);
	const opened = options.newWindowLabel
		? {
				windowLabel: options.newWindowLabel,
				deadline: Date.now() + NEW_WINDOW_WAIT_MS,
			}
		: undefined;
	const destination = opened
		? await waitForMountedWorkspaceWindow(
				targetDesktopId,
				opened.windowLabel,
				NEW_WINDOW_WAIT_MS,
			)
		: options.destination
			? await resolveMountedWorkspaceWindow(
					targetDesktopId,
					options.destination.windowLabel,
				)
			: await resolveReadyWorkspaceWindow(targetDesktopId);
	if (
		options.destination &&
		(destination.dockviewId !== options.destination.dockviewId ||
			destination.windowGeneration !== options.destination.windowGeneration ||
			destination.windowLabel !== options.destination.windowLabel)
	)
		throw new Error("The draft destination changed before transfer.");
	// Workspaces mounted in one WebView already share this same draft store.
	if (destination.windowLabel === getCurrentWebviewWindow().label) {
		if (
			!targets.every(({ item, target }) => {
				const owner = { desktopId: item.fromDesktopId, panelId: item.panelId };
				revalidateAgentChatDraftTarget(target, owner);
				return (
					isMountedPaneOwned(owner) &&
					!useStore.getState().chatDraftMoves[target.identity.agentId]
				);
			})
		)
			throw new Error(
				"The draft must be moved by the window containing its source pane.",
			);
		return commit([]);
	}
	const prepared: AgentChatDraftTransfer[] = [];
	let commitAttempted = false;
	try {
		for (const { item, target } of targets) {
			// Every window answers this one. After a window was opened they get what
			// is left of its limit: it is busy right after it loads, and another
			// window may itself still be loading.
			const source = await resolveMountedPaneWindow(
				item.panelId,
				undefined,
				undefined,
				opened && leftUntil(opened.deadline),
			);
			if (
				source.windowLabel !== getCurrentWebviewWindow().label ||
				source.desktopId !== item.fromDesktopId
			)
				throw new Error(
					"The draft must be moved by the window containing its source pane.",
				);
			// The new window is read again last: closed while the others were
			// asked, it would be sent a draft that nobody answers for minutes.
			if (opened) {
				const still = await waitForMountedWorkspaceWindow(
					targetDesktopId,
					opened.windowLabel,
					leftUntil(opened.deadline),
				);
				if (
					still.dockviewId !== destination.dockviewId ||
					still.windowGeneration !== destination.windowGeneration
				)
					throw new Error("The draft destination changed before transfer.");
			}
			const expected = useStore.getState().chatDrafts[target.identity.agentId];
			const request = parseAgentChatDraftMoveRequest({
				step: "stage",
				transfer: {
					id: crypto.randomUUID(),
					digest: `sha256:${"0".repeat(64)}`,
					target,
					source,
					destination,
				},
				drafts: expected ?? {},
			});
			if (request?.step !== "stage")
				throw new Error("The composed draft cannot be transferred.");
			const packet: AgentChatDraftPacket = {
				transfer: {
					...request.transfer,
					digest: await draftTransferDigest(request.transfer, request.drafts),
				},
				drafts: request.drafts,
			};
			revalidateMountedPaneWindow(source);
			revalidateAgentChatDraftTarget(target, {
				desktopId: source.desktopId,
				panelId: source.paneId,
			});
			useStore
				.getState()
				.applyChatDraftMove({ action: "begin", packet, expected });
			prepared.push(packet.transfer);
			const receipt = await requestAgentSessionDraftMove({
				step: "stage",
				...packet,
			});
			if (receipt.status !== "staged")
				throw new Error("The destination did not stage the draft.");
		}
		for (const transfer of prepared) {
			revalidateMountedPaneWindow(transfer.source);
			revalidateAgentChatDraftTarget(transfer.target, {
				desktopId: transfer.source.desktopId,
				panelId: transfer.source.paneId,
			});
		}
		commitAttempted = true;
		const outcome = commit(prepared);
		const receipt = outcome instanceof Promise ? await outcome : outcome;
		// Even a partial layout outcome can have crossed a destructive boundary.
		// Retain every prepared record until explicit recovery resolves it.
		if (receipt.movedPanelIds.length > 0)
			for (const transfer of prepared) {
				if (receipt.movedPanelIds.includes(transfer.source.paneId))
					useStore
						.getState()
						.applyChatDraftMove({ action: "mark_moved", transfer });
			}
		if (
			prepared.some(
				(transfer) => !receipt.movedPanelIds.includes(transfer.source.paneId),
			)
		)
			throw new Error("The layout did not move every prepared draft pane.");
		await durableAppStorage.flush();
		for (const transfer of prepared) {
			const committed = await requestAgentSessionDraftMove({
				step: "commit",
				transfer,
			});
			if (committed.status !== "committed")
				throw new Error("The draft destination has not confirmed the move.");
			useStore.getState().applyChatDraftMove({
				action: "release",
				transfer,
				receipt: committed,
			});
		}
		return receipt;
	} catch (error) {
		if (!commitAttempted) {
			for (const transfer of prepared) {
				try {
					const aborted = await requestAgentSessionDraftMove({
						step: "abort",
						transfer,
					});
					if (aborted.status !== "aborted") continue;
					revalidateMountedPaneWindow(transfer.source);
					useStore.getState().applyChatDraftMove({
						action: "release",
						transfer,
						receipt: aborted,
					});
				} catch {
					/* An uncertain peer retains both its transfer ID and the source bytes. */
				}
			}
		}
		throw error;
	}
}
