import { useMemo, useRef } from "react";
import { shallow } from "zustand/shallow";
import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationContract";
import {
	type ObservedTurnSettings,
	observedTurnSettings,
} from "@/lib/agents/chat/observedRuntimeFacts";

/** What a Chat's runtime last said it runs (#2718), kept while the same
 * runtime runs: the page holds only its newest rows, so a turn longer than
 * the page pushes the report out until the turn's end writes it again. A
 * session that begins or ends after the report drops it. */
export function useObservedTurnSettings(
	rows: AgentTimelineRowV1[] | undefined,
	runtime: string | null,
): ObservedTurnSettings | null {
	const observed = useMemo(
		() => observedTurnSettings(rows ? { rows } : undefined),
		[rows],
	);
	return (
		useKeptObservation<ObservedTurnSettings | null>(
			runtime,
			[observed],
			(previous) => (observed === undefined ? previous : observed),
		) ?? null
	);
}

/** A page can lose an observation as newer rows arrive. Give the reader its
 * last value only while it still belongs to the same runtime or conversation.
 * It reads again only when one of `inputs` changed, not for every keystroke. */
export function useKeptObservation<T>(
	key: string | null,
	inputs: readonly unknown[],
	read: (previous: T | undefined) => T | undefined,
) {
	const kept = useRef<{
		key: string;
		inputs: readonly unknown[];
		value: T | undefined;
	} | null>(null);
	if (key === null) return;
	const last = kept.current?.key === key ? kept.current : null;
	if (last && shallow(last.inputs, inputs)) return last.value;
	const value = read(last?.value);
	kept.current = { key, inputs, value };
	return value;
}
