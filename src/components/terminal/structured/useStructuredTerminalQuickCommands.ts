import { type MutableRefObject, useEffect, useRef } from "react";
import type { InputReceipt } from "@/contracts/terminalStateProtocol";
import type { HeldDraft } from "@/lib/agents/heldPrompts";
import { createTerminalDraftResolutionInput } from "@/lib/terminal/interaction/terminalDraftResolutionInput";
import { terminalPaneInputAction } from "@/lib/terminal/interaction/terminalPaneInputAction";
import { createTerminalQuickCommandInput } from "@/lib/terminal/interaction/terminalQuickCommandInput";
import {
	encodeTerminalDraftResolutionIntent,
	encodeTerminalKeyIntent,
	encodeTerminalPasteIntent,
} from "@/lib/terminal/state/terminalInputIntent";
import { registerPaneActions } from "@/lib/workspace/pane/paneActionRegistry";
import {
	publishPaneHeldDraft,
	registerPaneHeldDraftResolver,
} from "@/lib/workspace/pane/paneHeldDraft";
import { registerPaneQuickCommandTarget } from "@/lib/workspace/pane/paneQuickCommandTarget";
import type { StructuredTerminalViewportTransport } from "./structuredTerminalViewportTransportContract";

/** The routes by which surfaces outside the terminal write into it: quick
 * commands, the pane's `terminal.input` action, and the person's Send or
 * Clear of the unsent text that holds the agent's messages (the pane header's
 * held-messages popover). Each is bound to the current attachment and epoch,
 * and settles on its own input receipt. */
export function useStructuredTerminalQuickCommands(options: {
	paneId?: string;
	surfaceId: string;
	attachmentId: string;
	terminalEpoch: string | null;
	inputReady: boolean;
	observerIdRef: MutableRefObject<string | undefined>;
	receiptObserverRef: MutableRefObject<
		((receipt: InputReceipt) => void) | undefined
	>;
	heldDraftObserverRef: MutableRefObject<
		((heldDraft: HeldDraft | undefined) => void) | undefined
	>;
	readLatestCompleteFrame: StructuredTerminalViewportTransport["readLatestCompleteFrame"];
	sendUserInput: (
		encode: Parameters<StructuredTerminalViewportTransport["sendInput"]>[0],
	) => bigint | undefined;
	/** Sends the pane's first size if it hasn't gone out yet. Later sizes keep
	 * to the resize transaction, such as a splitter drag. */
	sendFirstSize: () => void;
	focus: () => void;
}) {
	const latest = useRef(options);
	latest.current = options;
	const {
		paneId,
		surfaceId,
		attachmentId,
		terminalEpoch,
		inputReady,
		receiptObserverRef,
		heldDraftObserverRef,
	} = options;
	// The text arrives with the agent's runtime state on this pane's own
	// stream, and lives only as long as this pane.
	heldDraftObserverRef.current = (heldDraft) =>
		publishPaneHeldDraft(surfaceId, heldDraft);
	useEffect(
		() => () => publishPaneHeldDraft(surfaceId, undefined),
		[surfaceId],
	);
	useEffect(() => {
		if (!inputReady) return;
		const isCurrent = () =>
			latest.current.inputReady &&
			latest.current.attachmentId === attachmentId &&
			latest.current.terminalEpoch === terminalEpoch &&
			latest.current.observerIdRef.current === attachmentId;
		const controller = createTerminalQuickCommandInput({
			isCurrent,
			canPasteMultiline: () =>
				latest.current.readLatestCompleteFrame()?.frame.inputModes
					?.bracketedPaste === true,
			paste: (text) => {
				// The size goes first on the same stream. A shell redraws a line
				// that was typed before it, which shows the line twice.
				latest.current.sendFirstSize();
				return latest.current.sendUserInput((recordId, fence) =>
					encodeTerminalPasteIntent(recordId, fence, text),
				);
			},
			enter: () =>
				latest.current.sendUserInput((recordId, fence) =>
					encodeTerminalKeyIntent(recordId, fence, {
						key: "Enter",
						code: "Enter",
						shiftKey: false,
						altKey: false,
						ctrlKey: false,
						metaKey: false,
						repeat: false,
						getModifierState: () => false,
					}),
				),
		});
		const draftResolution = createTerminalDraftResolutionInput({
			isCurrent,
			send: (revision, resolution) =>
				latest.current.sendUserInput((recordId, fence) =>
					encodeTerminalDraftResolutionIntent(
						recordId,
						fence,
						revision,
						resolution,
					),
				),
		});
		const onReceipt = (receipt: InputReceipt) => {
			controller.onReceipt(receipt);
			draftResolution.onReceipt(receipt);
		};
		receiptObserverRef.current = onReceipt;
		const unregisterDraftResolution = registerPaneHeldDraftResolver(
			surfaceId,
			draftResolution.resolve,
		);
		const unregister = registerPaneQuickCommandTarget(surfaceId, (command, options) => {
			if (!options?.keepFocus) latest.current.focus();
			return controller.run(command);
		});
		const unregisterAction = paneId
			? registerPaneActions({
					owner: controller,
					paneId,
					actions: {
						"terminal.input": terminalPaneInputAction((command) =>
							controller.run(command),
						),
					},
				})
			: undefined;
		return () => {
			unregisterAction?.();
			unregister();
			unregisterDraftResolution();
			controller.dispose();
			draftResolution.dispose();
			if (receiptObserverRef.current === onReceipt)
				receiptObserverRef.current = undefined;
		};
	}, [
		paneId,
		surfaceId,
		attachmentId,
		terminalEpoch,
		inputReady,
		receiptObserverRef,
	]);
}
