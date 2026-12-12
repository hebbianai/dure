import { type RefObject, useCallback, useEffect, useRef, useState } from "react";
import { hmux } from "@/lib/ipc";
import { createTerminalPresentationQueue } from "@/lib/terminal/presentation/terminalPresentationQueue";
import type { TerminalPresentationRole } from "@/lib/terminal/presentation/terminalPresentationRoleStore";
import type { InstalledTerminalViewportFrame } from "@/lib/terminal/state/structuredTerminalViewport";
import type { TerminalViewportFrameReplica } from "@/lib/terminal/state/terminalViewportFrameReplica";
import type { StructuredTerminalAttachmentIdentity } from "./structuredTerminalViewportTransportContract";

type Replica = TerminalViewportFrameReplica<InstalledTerminalViewportFrame>;

/** How fast a pane's pictures arrive and are painted, which follows whether
 * the person works in it. The native client paces the frames of a background
 * pane, so that none crosses IPC only to be replaced, and the paint queue
 * admits what arrives.
 *
 * An attachment starts unpaced: the caller runs `publishPace` once each
 * attach is done. */
export function useStructuredTerminalPresentationPace({
	presentationRole,
	attachedObserverRef,
	isCurrentAttachment,
	commit,
}: {
	readonly presentationRole: TerminalPresentationRole;
	readonly attachedObserverRef: RefObject<string | undefined>;
	/** The first render's is kept, as `commit`'s is. */
	readonly isCurrentAttachment: (
		attachment: StructuredTerminalAttachmentIdentity,
		requireAttached: boolean,
	) => boolean;
	readonly commit: (
		attachment: StructuredTerminalAttachmentIdentity,
		candidate: Replica,
	) => void;
}) {
	const roleRef = useRef(presentationRole);
	roleRef.current = presentationRole;
	const [queue] = useState(() =>
		createTerminalPresentationQueue<
			StructuredTerminalAttachmentIdentity,
			Replica
		>({
			readRole: () => roleRef.current,
			isCurrent: (attachment) => isCurrentAttachment(attachment, true),
			commit,
		}),
	);
	const background = presentationRole === "background";
	const publishPace = useCallback(() => {
		const observerId = attachedObserverRef.current;
		if (!observerId) return;
		void hmux
			.setStructuredTerminalBackground(
				observerId,
				roleRef.current === "background",
			)
			.catch((cause) =>
				console.warn("[hmux] structured frame pace failed", cause),
			);
	}, [attachedObserverRef]);
	useEffect(() => queue.refreshRole(), [queue, presentationRole]);
	// Hovering and working in the pane are the same to the native client.
	useEffect(publishPace, [publishPace, background]);
	return { queue, publishPace };
}
