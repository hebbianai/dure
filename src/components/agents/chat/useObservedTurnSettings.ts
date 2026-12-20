import { useMemo, useRef } from "react";
import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationContract";
import {
	type ObservedTurnSettings,
	observedTurnSettings,
} from "@/lib/agents/chat/observedRuntimeFacts";

/** What a Chat's runtime last said it runs (#2718), kept while the same
 * runtime runs: the page holds only its newest rows, so a turn longer than
 * the page pushes the report out until the turn's end writes it again. */
export function useObservedTurnSettings(
	rows: AgentTimelineRowV1[] | undefined,
	runtime: string | null,
): ObservedTurnSettings | null {
	const observed = useMemo(
		() => observedTurnSettings(rows ? { rows } : undefined),
		[rows],
	);
	const kept = useRef<{
		runtime: string;
		settings: ObservedTurnSettings;
	} | null>(null);
	if (observed && runtime !== null) kept.current = { runtime, settings: observed };
	if (observed) return observed;
	return runtime !== null && kept.current?.runtime === runtime
		? kept.current.settings
		: null;
}
