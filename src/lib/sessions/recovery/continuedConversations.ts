import { create } from "zustand";
import { persist } from "zustand/middleware";
import { asRecord } from "@/lib/payloadGuards";
import { createReferenceAwareLocalStorage } from "@/lib/persistence/persistStorage";

/** Which Agent went on with each ended Agent's conversation, once its Host
 * proved it. It is how this app tells news from what it already acted on: a
 * name moves once, and a person who opens an ended record after that wants to
 * read that record. It says nothing about who runs the conversation now. */
export interface ContinuedConversations {
	/** Ended Agent id → the Agent that went on. */
	readonly nextAgentIds: Readonly<Record<string, string>>;
}

function normalizeNextAgentIds(value: unknown): Record<string, string> {
	return Object.fromEntries(
		Object.entries(asRecord(value) ?? {}).filter(
			(entry): entry is [string, string] =>
				typeof entry[1] === "string" && entry[1].length > 0,
		),
	);
}

export const useContinuedConversations = create<ContinuedConversations>()(
	persist(() => ({ nextAgentIds: {} }) as ContinuedConversations, {
		name: "agent-ide-continued-conversations",
		version: 1,
		storage: createReferenceAwareLocalStorage(),
		merge: (persisted, current) => ({
			...current,
			nextAgentIds: normalizeNextAgentIds(asRecord(persisted)?.nextAgentIds),
		}),
	}),
);

/** Records that `nextId` goes on after each of `endedIds`. An Agent that goes
 * on is no longer one that ended, so going back to an earlier Agent leaves no
 * loop. Records of Agents that are gone are dropped. */
export function recordContinuation(
	endedIds: Iterable<string>,
	nextId: string,
	knownAgentIds: ReadonlySet<string>,
): void {
	const { nextAgentIds } = useContinuedConversations.getState();
	const next: Record<string, string> = {};
	for (const [ended, continuing] of Object.entries(nextAgentIds)) {
		if (ended !== nextId && knownAgentIds.has(ended)) next[ended] = continuing;
	}
	for (const ended of endedIds) next[ended] ??= nextId;
	if (JSON.stringify(next) !== JSON.stringify(nextAgentIds)) {
		useContinuedConversations.setState({ nextAgentIds: next });
	}
}
