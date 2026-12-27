import { type RefObject, useCallback, useLayoutEffect, useRef } from "react";
import type { HmuxStructuredTerminalAccess } from "@/lib/ipc";
import type { InstalledTerminalViewportFrame } from "@/lib/terminal/state/structuredTerminalViewport";
import { terminalIntentReceiptPendingKinds } from "@/lib/terminal/state/terminalIntentReceiptSequence";
import type { TerminalViewportFrameReplica } from "@/lib/terminal/state/terminalViewportFrameReplica";
import type { UpstreamSequence } from "./structuredTerminalViewportTransportContract";

interface WriterRetirementOptions {
	workspaceActive: boolean;
	hasRetainedInteraction: () => boolean;
	hasRefusal: () => boolean;
	replicaRef: RefObject<
		TerminalViewportFrameReplica<InstalledTerminalViewportFrame>
	>;
	upstreamSequenceRef: RefObject<UpstreamSequence | undefined>;
	attachedObserverRef: RefObject<string | undefined>;
	setAccess: (access: HmuxStructuredTerminalAccess) => void;
}

/** Hands a hidden pane's writer over to a `hidden` attachment, but only after
 * its tail, receipts and interactions settle and no refused input still has to
 * be shown. They can still be open when the Space hides, for example while a
 * quick switch leaves an attach unfinished, so the caller runs the returned
 * check again after each delivery. `onScreen` says whether the pane shows. */
export function useStructuredTerminalWriterRetirement({
	workspaceActive,
	hasRetainedInteraction,
	hasRefusal,
	replicaRef,
	upstreamSequenceRef,
	attachedObserverRef,
	setAccess,
}: WriterRetirementOptions): {
	readonly retireSettledWriter: () => void;
	readonly onScreen: () => boolean;
} {
	const workspaceActiveRef = useRef(workspaceActive);
	workspaceActiveRef.current = workspaceActive;
	const onScreen = useCallback(() => workspaceActiveRef.current, []);
	const retireSettledWriter = useCallback(() => {
		if (workspaceActiveRef.current) return;
		const current = replicaRef.current;
		const sequence = upstreamSequenceRef.current;
		if (
			!sequence ||
			sequence.failed ||
			attachedObserverRef.current !== sequence.observerId ||
			current.frame?.frame.followTail !== true ||
			current.issuedIntentSeq !== current.appliedIntentSeq ||
			Object.values(terminalIntentReceiptPendingKinds(sequence.receipts)).some(
				Boolean,
			) ||
			hasRetainedInteraction() ||
			hasRefusal()
		) {
			return;
		}
		// Detaching the writer releases its width proposal on existing Hosts.
		// A replacement starts at the tail: keep pinned views and pending work
		// on their original attachment instead of losing history or receipts.
		setAccess("hidden");
	}, [
		attachedObserverRef,
		hasRefusal,
		hasRetainedInteraction,
		replicaRef,
		setAccess,
		upstreamSequenceRef,
	]);
	useLayoutEffect(() => {
		if (workspaceActive) setAccess("writer");
		else retireSettledWriter();
	}, [workspaceActive, retireSettledWriter, setAccess]);
	return { retireSettledWriter, onScreen };
}
