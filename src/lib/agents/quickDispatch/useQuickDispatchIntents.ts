import { useEffect, useState, useSyncExternalStore } from "react";

import {
	quickDispatchIntentsSnapshot,
	subscribeQuickDispatchIntents,
} from "./quickDispatchIntent";
import { nextSlowStartMs } from "./quickDispatchNotice";

/** The starts in the journal, as any window last wrote them, and the time,
 *  which moves on when one of them becomes a slow one. */
export function useQuickDispatchIntents() {
	const intents = useSyncExternalStore(subscribeQuickDispatchIntents, quickDispatchIntentsSnapshot);
	const [nowMs, setNowMs] = useState(() => Date.now());
	useEffect(() => {
		const at = nextSlowStartMs(intents, nowMs);
		if (at === null) return;
		const timer = setTimeout(() => setNowMs(Date.now()), Math.max(0, at - Date.now()));
		return () => clearTimeout(timer);
	}, [intents, nowMs]);
	return { intents, nowMs };
}
