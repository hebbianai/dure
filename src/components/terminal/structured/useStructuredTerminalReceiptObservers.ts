import { useCallback, useRef } from "react";
import type { InputReceipt } from "@/contracts/terminalStateProtocol";
import type { HeldDraft } from "@/lib/agents/heldPrompts";
import { observeTerminalContent } from "@/lib/terminal/presentation/terminalContentNote";
import type {
	StructuredTerminalViewportFrameReceipt,
} from "./structuredTerminalViewportTransportContract";
import type { StructuredTerminalPaneHealthPublisher } from "./useStructuredTerminalPaneHealth";

type InputReceiptObserver = (receipt: InputReceipt) => void;
type HeldDraftObserver = (heldDraft: HeldDraft | undefined) => void;
type ViewportFrameObserver = (
	receipt: StructuredTerminalViewportFrameReceipt,
) => void;

/** Fan out transport receipts without making transport depend on UI consumers. */
export function useStructuredTerminalReceiptObservers(
	publishPaneHealth: StructuredTerminalPaneHealthPublisher,
	surfaceId: string,
) {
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
			observeTerminalContent(surfaceId, receipt.contentReduced);
			publishPaneHealth({
				kind: "frame_received",
				terminalEpoch: receipt.terminalEpoch,
				sequence: receipt.throughOutputSeq.toString(),
			});
		},
		[publishPaneHealth, surfaceId],
	);

	return {
		inputReceiptObserverRef,
		textInputReceiptObserverRef,
		quickCommandReceiptObserverRef,
		inputLatencyReceiptObserverRef,
		inputLatencyFrameObserverRef,
		heldDraftObserverRef,
		onInputReceipt,
		onViewportFrameReceived,
		onHeldDraft,
	};
}
