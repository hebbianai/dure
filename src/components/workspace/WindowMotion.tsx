import { type ReactNode, useMemo, useSyncExternalStore } from "react";
import { EndlessMotion } from "@/components/ui/endless-motion";
import {
	currentWindowIsFocused,
	subscribeCurrentWindowFocus,
} from "@/lib/workspace/window/currentWindowFocus";

/** The root of a window: what moves without end inside rests while the window
 * is not in front. A hidden or covered window is not in front either. Only
 * what moves is drawn again. */
export function WindowMotion({
	always = false,
	children,
}: {
	/** For a QA page whose window never comes to the front. */
	always?: boolean;
	children: ReactNode;
}) {
	const inFront = useSyncExternalStore(
		subscribeCurrentWindowFocus,
		currentWindowIsFocused,
	);
	const moves = always || inFront;
	const since = useMemo(() => (moves ? performance.now() : null), [moves]);
	return <EndlessMotion value={since}>{children}</EndlessMotion>;
}
