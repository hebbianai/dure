import { useLayoutEffect, useRef } from "react";
import {
	clearHmuxPaneHealth,
	replaceHmuxPaneSession,
} from "@/lib/terminal/hmuxPaneHealthStore";
import { structuredTerminalAttachmentKey } from "@/lib/terminal/structuredTerminalRecordAdapter";
import type { HmuxPaneBindingV1 } from "@/lib/terminal/terminalBinding";

/** A pane's health speaks for the binding the pane presents. Ordinary hiding
 * retains the binding's last exact frame. Replacing the binding, or handing
 * its presentation to another window, retires the observation before a
 * replacement renderer can publish a frame in the layout phase.
 *
 * Every view that stands for a pane's session uses this, with a terminal or
 * without one: no frame will correct a stale word where none is attached. */
export function useHmuxPaneHealthLifetime(
	paneHealthId: string | undefined,
	binding: HmuxPaneBindingV1 | undefined,
	presentedElsewhere = false,
): void {
	const attachmentKey = binding && structuredTerminalAttachmentKey(binding);
	const presented = useRef<string | undefined>(undefined);
	useLayoutEffect(() => {
		const previous = presented.current;
		presented.current = paneHealthId && attachmentKey;
		if (!paneHealthId) return;
		if (previous && attachmentKey && previous !== attachmentKey) {
			replaceHmuxPaneSession(paneHealthId);
		}
		return () => clearHmuxPaneHealth(paneHealthId);
	}, [paneHealthId, attachmentKey, presentedElsewhere]);
}
