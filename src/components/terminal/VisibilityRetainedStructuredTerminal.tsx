import { useCallback, useRef, useSyncExternalStore } from "react";
import { ReducedTerminalNote } from "@/components/terminal/ReducedTerminalNote";
import { ReleasedTerminalWatch } from "@/components/terminal/ReleasedTerminalWatch";
import { useSessionDockTaken } from "@/components/terminal/SessionRegion";
import { StructuredTerminalView } from "@/components/terminal/structured/StructuredTerminalView";
import type { StructuredTerminalViewProps } from "@/components/terminal/structured/structuredTerminalViewContract";
import type { TerminalViewProps } from "@/components/terminal/TerminalViewProps";
import { TerminalContentNote } from "@/components/terminal/TerminalContentNote";
import { useDockedTerminalLift } from "@/components/terminal/useDockedTerminalLift";
import {
	useWorkspaceRuntimeActive,
	useWorkspaceRuntimeDesktopId,
	useWorkspaceTerminalPresentationHover,
} from "@/components/workspace/WorkspaceRuntimeContext";
import {
	REDUCED_TERMINAL_NOTE_HEIGHT_PX,
	useReducedTerminalNote,
} from "@/lib/terminal/geometry/terminalCellLimit";
import { useTerminalContentNote } from "@/lib/terminal/presentation/terminalContentNote";
import { cloneTerminalPresentationSnapshot } from "@/lib/terminal/presentation/terminalPresentationSnapshot";
import { cn } from "@/lib/utils";

const readDocumentVisibility = () => document.visibilityState === "visible";
const readServerDocumentVisibility = () => true;

/** Releases the active desktop's transport while the window is hidden, keeping
 * the last committed pixels until the replacement attachment has completed its
 * first paint. A free terminal is watched meanwhile, so that it still alerts.
 * Retained hidden-desktop presentations stay attached: releasing
 * them too would make every window restore re-attach all warm desktops at
 * once, ahead of the panes the user is actually looking at. */
export function VisibilityRetainedStructuredTerminal({
	binding,
	...props
}: TerminalViewProps & StructuredTerminalViewProps) {
	const workspaceActive = useWorkspaceRuntimeActive();
	const desktopId = useWorkspaceRuntimeDesktopId();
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

	const surfaceId = props.surfaceId ?? props.sessionId;
	// A message about the session takes the same edge as the notes about its
	// picture, and says what matters more.
	const message = useSessionDockTaken();
	const contentNote = useTerminalContentNote(surfaceId) && !message;
	const docked = message || contentNote;
	const reducedNote = useReducedTerminalNote(surfaceId) && !docked;
	const surfaceRef = useRef<HTMLDivElement>(null);
	const gridRef = useRef<HTMLDivElement>(null);
	useDockedTerminalLift(surfaceRef, gridRef, docked, message);

	return (
		<div
			ref={surfaceRef}
			data-pane-surface="own"
			// Clipped, not hidden: focusing the input would scroll a hidden box.
			className="h-full w-full overflow-clip bg-surface-terminal"
			onPointerEnter={() => setHovered(true)}
			onPointerLeave={() => setHovered(false)}
		>
			<div
				ref={gridRef}
				data-testid="terminal-grid-box"
				// The session region's height, whatever of it a message takes.
				className={cn("relative w-full", docked ? "h-[100cqh]" : "h-full")}
			>
				<div
					ref={snapshotHostRef}
					aria-hidden="true"
					data-testid="terminal-presentation-snapshot"
					className="pointer-events-none absolute inset-0 z-[1] size-full select-none overflow-hidden"
				/>
				{documentVisible || !workspaceActive ? (
					<div
						ref={liveHostRef}
						className="absolute inset-0 size-full"
						style={
							reducedNote
								? {
										["--terminal-under-dock" as string]: `${REDUCED_TERMINAL_NOTE_HEIGHT_PX}px`,
									}
								: undefined
						}
					>
						<StructuredTerminalView
							{...props}
							binding={binding}
							onFirstPaint={onFirstPaint}
						/>
					</div>
				) : props.alertsWhileReleased && props.surfaceId ? (
					<ReleasedTerminalWatch
						{...props}
						binding={binding}
						surfaceId={props.surfaceId}
						desktopId={desktopId}
					/>
				) : null}
				{reducedNote && <ReducedTerminalNote surfaceId={surfaceId} />}
				{contentNote && <TerminalContentNote surfaceId={surfaceId} />}
			</div>
		</div>
	);
}
