import { useEffect } from "react";
import {
	type FirstStartHint,
	retireFirstStartHints,
	seenFirstStartHints,
} from "@/lib/onboarding/firstStartHistory";
import { useStore } from "@/store";

export function retireFirstStartHistory(ids: readonly FirstStartHint[]) {
	const store = useStore.getState();
	const seen = seenFirstStartHints(store.uiPrefs);
	if (ids.some((id) => !seen.includes(id)))
		store.setUiPrefs(retireFirstStartHints(store.uiPrefs, ids));
}

/** Client presentation history; agent and conversation facts stay with their owners. */
export function useFirstStartHistory(ready = true) {
	const prefs = useStore((state) => state.uiPrefs);
	const startedBefore = useStore(
		(state) => state.agents.length > 0 || state.stats.agentsStarted > 0,
	);
	useEffect(() => {
		if (!ready) return;
		const store = useStore.getState();
		if (store.uiPrefs.firstStartHintsSeen === undefined)
			store.setUiPrefs({
				firstStartHintsSeen: seenFirstStartHints(store.uiPrefs),
			});
	}, [ready]);
	return { seen: seenFirstStartHints(prefs), startedBefore };
}
