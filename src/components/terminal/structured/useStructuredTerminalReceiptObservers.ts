import { useCallback, useRef } from "react";
import type { InputReceipt } from "@/contracts/terminalStateProtocol";
import type { HeldDraft } from "@/lib/agents/heldPrompts";
import {
	endTerminalContent,
	observeTerminalContent,
} from "@/lib/terminal/presentation/terminalContentNote";
import type { HmuxSessionExitReceipt } from "@/lib/terminal/structuredTerminalRecord";
import type { HmuxPaneConnectionState } from "@/lib/terminal/terminalHealth";
import type { StructuredTerminalViewportFrameReceipt } from "./structuredTerminalViewportTransportContract";
import type { StructuredTerminalPaneHealthPublisher } from "./useStructuredTerminalPaneHealth";

type InputReceiptObserver = (receipt: InputReceipt) => void;
type HeldDraftObserver = (heldDraft: HeldDraft | undefined) => void;
type ViewportFrameObserver = (
	receipt: StructuredTerminalViewportFrameReceipt,
) => void;

/** Fan out transport receipts without making transport depend on UI consumers. */
export function useStructuredTerminalReceiptObservers({
	surfaceId,
	publishPaneHealth,
	onHmuxSessionExit,
}: {
	readonly surfaceId: string;
	readonly publishPaneHealth: StructuredTerminalPaneHealthPublisher;
	readonly onHmuxSessionExit?: (receipt: HmuxSessionExitReceipt) => void;
}) {
	const inputReceiptObserverRef = useRef<InputReceiptObserver>(undefined);
	const textInputReceiptObserverRef = useRef<InputReceiptObserver>(undefined);
	const quickCommandReceiptObserverRef = useRef<InputReceiptObserver>(undefined);
	const inputLatencyReceiptObserverRef =
		useRef<InputReceiptObserver>(undefined);
	const inputLatencyFrameObserverRef = useRef<ViewportFrameObserver>(undefined);
	const heldDraftObserverRef = useRef<HeldDraftObserver>(undefined);
	const onHeldDraft = useCallback((heldDraft: HeldDraft | undefined) => {
		heldDraftObserverRef.current?.(heldDraft);
	}, []);
	const onInputReceipt = useCallback((receipt: InputReceipt) => {
		inputReceiptObserverRef.current?.(receipt);
		textInputReceiptObserverRef.current?.(receipt);
		quickCommandReceiptObserverRef.current?.(receipt);
		inputLatencyReceiptObserverRef.current?.(receipt);
	}, []);
	const onViewportFrameReceived = useCallback(
		(receipt: StructuredTerminalViewportFrameReceipt) => {
			inputLatencyFrameObserverRef.current?.(receipt);
			observeTerminalContent(
				surfaceId,
				receipt.terminalEpoch,
				receipt.contentReduced,
			);
			publishPaneHealth({
				kind: "frame_received",
				terminalEpoch: receipt.terminalEpoch,
				sequence: receipt.throughOutputSeq.toString(),
			});
		},
		[publishPaneHealth, surfaceId],
	);
	const onPaneConnectionState = useCallback(
		(state: HmuxPaneConnectionState, reason?: string) => {
			// No frame follows that could say the screen is whole again.
			if (state === "error" || state === "ended") endTerminalContent(surfaceId);
			publishPaneHealth({ kind: "connection", state, reason });
		},
		[publishPaneHealth, surfaceId],
	);
	// Absent where nobody takes the exit: the transport asks for that.
	const onExit =
		onHmuxSessionExit &&
		((receipt: HmuxSessionExitReceipt) => {
			onPaneConnectionState("ended");
			onHmuxSessionExit(receipt);
		});

	return {
		inputReceiptObserverRef,
		textInputReceiptObserverRef,
		quickCommandReceiptObserverRef,
		inputLatencyReceiptObserverRef,
		inputLatencyFrameObserverRef,
		heldDraftObserverRef,
		transportObservers: {
			onHeldDraft,
			onInputReceipt,
			onViewportFrameReceived,
			onPaneConnectionState,
			onExit,
		},
	};
}
