import { useCallback, useRef, useSyncExternalStore } from "react";
import { StructuredTerminalView } from "@/components/terminal/structured/StructuredTerminalView";
import type { StructuredTerminalViewProps } from "@/components/terminal/structured/structuredTerminalViewContract";
import type { TerminalViewProps } from "@/components/terminal/TerminalViewProps";
import {
	useWorkspaceRuntimeActive,
	useWorkspaceTerminalPresentationHover,
} from "@/components/workspace/WorkspaceRuntimeContext";
import { cloneTerminalPresentationSnapshot } from "@/lib/terminal/presentation/terminalPresentationSnapshot";

const readDocumentVisibility = () => document.visibilityState === "visible";
const readServerDocumentVisibility = () => true;

/** Releases the active desktop's transport while the window is hidden, keeping
 * the last committed pixels until the replacement attachment has completed its
 * first paint. Retained hidden-desktop presentations stay attached: releasing
 * them too would make every window restore re-attach all warm desktops at
 * once, ahead of the panes the user is actually looking at. */
export function VisibilityRetainedStructuredTerminal({
	binding,
	...props
}: TerminalViewProps & StructuredTerminalViewProps) {
	const workspaceActive = useWorkspaceRuntimeActive();
	const workspaceActiveRef = useRef(workspaceActive);
	workspaceActiveRef.current = workspaceActive;
	const liveHostRef = useRef<HTMLDivElement>(null);
	const snapshotHostRef = useRef<HTMLDivElement>(null);
	const setHovered = useWorkspaceTerminalPresentationHover(props.paneApi?.id);
	const livePresentationPaintedRef = useRef(false);
	const retireLivePresentation = useCallback(() => {
		if (livePresentationPaintedRef.current) {
			const liveHost = liveHostRef.current;
			const snapshotHost = snapshotHostRef.current;
			if (liveHost && snapshotHost) {
				const snapshot = cloneTerminalPresentationSnapshot(liveHost);
				if (snapshot) snapshotHost.replaceChildren(snapshot);
			}
		}
		livePresentationPaintedRef.current = false;
	}, []);
	const clearSnapshot = useCallback(() => {
		snapshotHostRef.current?.replaceChildren();
	}, []);
	const subscribeDocumentVisibility = useCallback(
		(listener: () => void) => {
			const handleVisibilityChange = () => {
				// Only the active desktop releases its live view below, so only it
				// may cover itself with the snapshot until the replacement paints.
				if (!readDocumentVisibility() && workspaceActiveRef.current) {
					retireLivePresentation();
				}
				listener();
			};
			document.addEventListener("visibilitychange", handleVisibilityChange);
			return () =>
				document.removeEventListener(
					"visibilitychange",
					handleVisibilityChange,
				);
		},
		[retireLivePresentation],
	);
	const documentVisible = useSyncExternalStore(
		subscribeDocumentVisibility,
		readDocumentVisibility,
		readServerDocumentVisibility,
	);
	const onFirstPaint = useCallback(() => {
		livePresentationPaintedRef.current = true;
		clearSnapshot();
		props.onFirstPaint?.();
	}, [clearSnapshot, props.onFirstPaint]);

	return (
		<div
			data-pane-surface="own"
			// While a message is docked below, the terminal keeps the height its
			// grid was made for: nothing resizes the session, and its last rows
			// stay in view above the message with the rest a scroll away.
			className="flex h-full w-full flex-col-reverse overflow-hidden bg-surface-terminal group-data-docked/session:overflow-y-auto"
			onPointerEnter={() => setHovered(true)}
			onPointerLeave={() => setHovered(false)}
		>
			<div className="relative h-full w-full shrink-0 group-data-docked/session:h-[100cqh]">
				<div
					ref={snapshotHostRef}
					aria-hidden="true"
					data-testid="terminal-presentation-snapshot"
					className="pointer-events-none absolute inset-0 z-[1] size-full select-none overflow-hidden"
				/>
				{documentVisible || !workspaceActive ? (
					<div ref={liveHostRef} className="absolute inset-0 size-full">
						<StructuredTerminalView
							{...props}
							binding={binding}
							onFirstPaint={onFirstPaint}
						/>
					</div>
				) : null}
			</div>
		</div>
	);
}
