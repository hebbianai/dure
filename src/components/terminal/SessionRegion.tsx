import {
	createContext,
	type ReactNode,
	useCallback,
	useContext,
	useLayoutEffect,
	useMemo,
	useState,
} from "react";
import { createPortal } from "react-dom";

interface SessionDock {
	readonly element: HTMLElement | null;
	readonly taken: boolean;
	/** Takes the dock until the returned function is called. */
	occupy(): () => void;
}

const SessionDockContext = createContext<SessionDock | undefined>(undefined);

/** The part of a pane that shows a session, and below it the dock for what
 * Dure says about that session.
 *
 * A message docks; it never lies over the session. The last screen often says
 * why an agent stopped, and the pane's surfaces let what is behind them
 * through, so a cover would hide the one or mix with it (#1623). While the
 * dock is taken the session has that much less height; a terminal keeps its
 * grid all the same (useDockedTerminalLift).
 *
 * A pane that composes its session with more than the terminal makes its own
 * region; inside one, another is only its content. */
export function SessionRegion({ children }: { children: ReactNode }) {
	const outer = useContext(SessionDockContext);
	const [element, setElement] = useState<HTMLElement | null>(null);
	const [occupants, setOccupants] = useState(0);
	const occupy = useCallback(() => {
		setOccupants((count) => count + 1);
		return () => setOccupants((count) => count - 1);
	}, []);
	const taken = occupants > 0;
	const dock = useMemo<SessionDock>(
		() => ({ element, taken, occupy }),
		[element, taken, occupy],
	);
	if (outer) return children;
	return (
		<SessionDockContext.Provider value={dock}>
			<div
				data-slot="session-region"
				className="flex h-full min-h-0 flex-col [container-type:size]"
			>
				<div className="relative min-h-0 flex-1">{children}</div>
				<div ref={setElement} className="shrink-0" />
			</div>
		</SessionDockContext.Provider>
	);
}

/** Whether a message is docked below the session around this. */
export function useSessionDockTaken(): boolean {
	return useContext(SessionDockContext)?.taken ?? false;
}

/** On the terminal's own surface with a hairline above it. It takes at most half
 * of the region and scrolls. */
function Docked({ children }: { children: ReactNode }) {
	const dock = useContext(SessionDockContext);
	const message = (
		<div
			data-slot="session-message"
			className="max-h-[50cqh] overflow-y-auto border-t border-glass-hairline bg-surface-terminal px-3 py-2"
		>
			{children}
		</div>
	);
	if (!dock) return message;
	return dock.element && createPortal(message, dock.element);
}

/** A message about the region's session. */
export function DockedSessionMessage({ children }: { children: ReactNode }) {
	const occupy = useContext(SessionDockContext)?.occupy;
	useLayoutEffect(() => occupy?.(), [occupy]);
	return <Docked>{children}</Docked>;
}

/** A line about how a running terminal is shown, in the same place. It doesn't
 * take the dock: whoever shows it leaves the place to a message about the
 * session itself. */
export function DockedTerminalNote({ children }: { children: ReactNode }) {
	return <Docked>{children}</Docked>;
}
