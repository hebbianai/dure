import { useRef } from "react";
import { shallow } from "zustand/shallow";
import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationContract";
import {
	type KeptTurnSettings,
	type ObservedTurnSettings,
	reduceObservedTurnSettings,
} from "@/lib/agents/chat/observedRuntimeFacts";

/** What a Chat's runtime last said it runs (#2718), kept while the same
 * runtime runs: the page holds only its newest rows, so a turn longer than
 * the page pushes the report out until the turn's end writes it again. A
 * session that begins or ends after the report drops it, and a turn that
 * ends without writing a `ran` row clears any kept `started`. */
export function useObservedTurnSettings(
	rows: AgentTimelineRowV1[] | undefined,
	runtime: string | null,
): ObservedTurnSettings | null {
	return (
		useKeptObservation<KeptTurnSettings>(runtime, [rows], (previous) =>
			reduceObservedTurnSettings(previous, rows ? { rows } : undefined),
		)?.observed ?? null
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
