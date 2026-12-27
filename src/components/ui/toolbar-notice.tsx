import { createContext, type ReactNode, useContext } from "react";
import { createPortal } from "react-dom";

/** Where a toolbar too narrow for words puts what its controls have to say:
 * a line of its own under it. Null until that line is there. */
export const ToolbarNoticeLine = createContext<HTMLElement | null | undefined>(undefined);

/** A control's status or error: beside the control, or on the toolbar's own
 * line where it gives one. */
export function ToolbarNotice({ children }: { children: ReactNode }) {
	const line = useContext(ToolbarNoticeLine);
	if (line === undefined) return children;
	return line && createPortal(children, line);
}
