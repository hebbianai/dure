// The needs-person map for React surfaces. The window's one cached map keeps
// its reference until its content changes, so a surface re-renders when an
// agent starts or stops needing a person — never on terminal output or on a
// display-state change that leaves the map as it was.
import { useSyncExternalStore } from "react";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import type { NeedsPersonMap } from "@/lib/agents/needsPerson";
import { readNeedsPerson } from "@/lib/agents/needsPersonFacts";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { useFailedStarts } from "@/lib/work/failedStartStore";
import { readWorkNeedsPerson } from "@/lib/work/workRows";
import { useStore } from "@/store";

function subscribe(listener: () => void): () => void {
	const stopApp = useStore.subscribe(listener);
	const stopAttention = useAgentAttention.subscribe(listener);
	return () => {
		stopApp();
		stopAttention();
	};
}

export function useNeedsPerson(): NeedsPersonMap {
	return useSyncExternalStore(subscribe, readNeedsPerson, readNeedsPerson);
}

function subscribeWork(listener: () => void): () => void {
	const stopNeeds = subscribe(listener);
	const stopDirect = directConversations().subscribe(listener);
	const stopStarts = useFailedStarts.subscribe(listener);
	return () => {
		stopNeeds();
		stopDirect();
		stopStarts();
	};
}

/** The map as Work's rows and the counts that lead to them hold it
 * (`workNeedsPerson`): an exit only while the person's message waits for the
 * agent. It reads the conversations the direct list holds and keeps no watch
 * of its own. */
export function useWorkNeedsPerson(): NeedsPersonMap {
	return useSyncExternalStore(subscribeWork, readWorkNeedsPerson, readWorkNeedsPerson);
}
