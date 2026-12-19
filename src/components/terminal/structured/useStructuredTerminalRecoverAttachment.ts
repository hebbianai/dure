// recoverAttachment — extracted verbatim from
// useStructuredTerminalViewportTransport when 9b37efc45 pushed that file past
// the 900-line god-file ceiling. Same useCallback, same deps, same ref
// contract; the transport hook passes its refs/setters through unchanged so
// rerender and recovery semantics are identical.
import { type Dispatch, type MutableRefObject, type SetStateAction, useCallback } from "react";
import type {
	AttachmentRecoveryDisposition,
	AttachmentRecoveryHighWater,
	StructuredTerminalAttachmentIdentity,
	UpstreamSequence,
} from "./structuredTerminalViewportTransportContract";

const SIZE_CLOSES = 3;
const SIZE_CLOSES_MS = 10_000;

/** Ends the recovery of a view that its Host keeps closing for its size. Each
 * attach makes the terminal smaller only if the Host refuses it too. One that
 * is let in and closed after its first frames would go on forever, over SSH
 * with a login each time. The next recovery then reports the Host's refusal,
 * and the person can still reconnect. */
export function boundRecoveryOfSizeClose(
	code: string | undefined,
	closesRef: MutableRefObject<readonly number[]>,
	recoveryHighWaterRef: MutableRefObject<AttachmentRecoveryHighWater>,
	now = performance.now(),
): void {
	if (code !== "hmux_terminal_too_large") return;
	const closes = closesRef.current.filter((at) => now - at < SIZE_CLOSES_MS);
	closesRef.current = [...closes, now];
	if (closesRef.current.length >= SIZE_CLOSES) {
		recoveryHighWaterRef.current = { state: "waiting_for_seed" };
	}
}

export function useStructuredTerminalRecoverAttachment({
	isCurrentAttachment,
	cancelPendingPresentation,
	upstreamSequenceRef,
	recoveryHighWaterRef,
	setAttachmentGeneration,
}: {
	isCurrentAttachment: (
		attachment: StructuredTerminalAttachmentIdentity,
		requireAttached?: boolean,
	) => boolean;
	cancelPendingPresentation: (
		attachment: StructuredTerminalAttachmentIdentity,
	) => void;
	upstreamSequenceRef: MutableRefObject<UpstreamSequence | undefined>;
	recoveryHighWaterRef: MutableRefObject<AttachmentRecoveryHighWater>;
	setAttachmentGeneration: Dispatch<SetStateAction<number>>;
}) {
	return useCallback(
		(
			attachment: StructuredTerminalAttachmentIdentity,
		): AttachmentRecoveryDisposition => {
			if (!isCurrentAttachment(attachment)) return { status: "stale" };
			const sequence = upstreamSequenceRef.current;
			if (!sequence || sequence.attachment !== attachment) {
				return { status: "stale" };
			}
			if (sequence.failed) return { status: "duplicate" };
			sequence.failed = true;
			cancelPendingPresentation(attachment);
			if (recoveryHighWaterRef.current.state !== "armed") {
				return { status: "bounded" };
			}
			recoveryHighWaterRef.current = { state: "waiting_for_seed" };
			setAttachmentGeneration((generation) => generation + 1);
			return { status: "started" };
		},
		[
			cancelPendingPresentation,
			isCurrentAttachment,
			recoveryHighWaterRef,
			setAttachmentGeneration,
			upstreamSequenceRef,
		],
	);
}
