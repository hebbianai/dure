import { lazy, Suspense, useCallback, useEffect } from "react";
import { LazyOverlayFallback } from "@/components/common/LazyOverlayFallback";
import {
	onQuickDispatchRequest,
	type QuickDispatchPrefill,
} from "@/lib/agents/quickDispatch/quickDispatchActivation";
import { useCatalogShortcuts } from "@/lib/settings/catalogShortcuts";
import { useOverlayActivation } from "@/lib/ui/overlayActivation";

import { QuickDispatchNotices } from "./QuickDispatchNotices";

const QuickDispatchOverlay = lazy(() =>
	import("@/components/agents/quickDispatch/QuickDispatchOverlay").then(
		(module) => ({ default: module.QuickDispatchOverlay }),
	),
);

/** Keep the quick-dispatch overlay's compose surface, attachment handling,
 *  and chip menus out of cold startup. Mirrors LazyNativeSearchDialog's
 *  activation story: this tiny launcher owns the global ⌘N keydown so the
 *  shortcut cannot disappear while the heavy chunk is still loading, and it
 *  unmounts the overlay entirely on close so every reopen starts clean.
 *  Being always mounted, it also carries the line about the starts under way
 *  (QuickDispatchNotices), so the gap between Enter and the pane opening is
 *  narrated. */
export function LazyQuickDispatchOverlay() {
	const { activation, open, close } = useOverlayActivation<{
		prefill?: QuickDispatchPrefill;
	}>();
	const activate = useCallback(
		(prefill?: QuickDispatchPrefill) => open({ prefill }),
		[open],
	);

	useCatalogShortcuts("capture", [
		{ id: "quick-dispatch", yieldTo: ["terminal-first"], run: () => activate() },
	]);

	// Menus reach the same surface through the request bus rather than
	// mounting the overlay themselves — one owner of `open`, one lazy chunk.
	useEffect(() => onQuickDispatchRequest(activate), [activate]);

	return (
		<>
			<QuickDispatchNotices dialogOpen={activation !== null} />
			{activation && (
				<Suspense fallback={<LazyOverlayFallback />}>
					<QuickDispatchOverlay
						key={activation.revision}
						open
						prefill={activation.prefill}
						onClose={close}
					/>
				</Suspense>
			)}
		</>
	);
}
