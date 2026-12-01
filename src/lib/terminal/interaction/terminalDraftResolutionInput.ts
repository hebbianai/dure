import {
	type InputReceipt,
	InputRefusalReason,
} from "@/contracts/terminalStateProtocol";
import type {
	HeldDraftOutcome,
	HeldDraftResolution,
} from "@/lib/workspace/pane/paneHeldDraft";

/** One decision about the unsent text at a time, settled by its own input
 * receipt. No retries: a refused decision means the text or a dialog changed,
 * and the person decides again on what they now see. */
export function createTerminalDraftResolutionInput(options: {
	isCurrent: () => boolean;
	send: (
		revision: bigint,
		resolution: HeldDraftResolution,
	) => bigint | undefined;
}) {
	let disposed = false;
	let pending:
		| { recordId: bigint; settle: (outcome: HeldDraftOutcome) => void }
		| undefined;
	const settle = (outcome: HeldDraftOutcome) => {
		const operation = pending;
		pending = undefined;
		operation?.settle(outcome);
	};
	return {
		resolve(
			revision: bigint,
			resolution: HeldDraftResolution,
		): Promise<HeldDraftOutcome> {
			if (disposed || pending || !options.isCurrent())
				return Promise.resolve("unavailable");
			const recordId = options.send(revision, resolution);
			if (recordId === undefined) return Promise.resolve("unavailable");
			return new Promise((resolve) => {
				pending = { recordId, settle: resolve };
			});
		},
		onReceipt(receipt: InputReceipt) {
			if (!pending || pending.recordId !== receipt.inReplyToRecordId) return;
			if (receipt.outcome.case === "writtenToPty") settle("written");
			else if (
				receipt.outcome.case === "refused" &&
				receipt.outcome.value.reason === InputRefusalReason.DRAFT_CHANGED
			)
				settle("changed");
			else settle("unavailable");
		},
		dispose() {
			disposed = true;
			settle("unavailable");
		},
	};
}
