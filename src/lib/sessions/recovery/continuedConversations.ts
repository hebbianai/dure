import { create } from "zustand";
import { persist } from "zustand/middleware";
import { asRecord } from "@/lib/payloadGuards";
import { createReferenceAwareLocalStorage } from "@/lib/persistence/persistStorage";

/** One continuation this app has acted on. */
export interface ContinuedConversation {
	/** The Agent that went on. */
	readonly nextAgentId: string;
	/** Its name had not been read from its backend yet, so none moved. */
	readonly nameAwaited?: true;
}

export type ContinuedConversationsByEndedAgent = Readonly<
	Record<string, ContinuedConversation>
>;

const STORAGE_KEY = "agent-ide-continued-conversations";

function normalizeContinued(value: unknown): ContinuedConversationsByEndedAgent {
	return Object.fromEntries(
		Object.entries(asRecord(value) ?? {}).flatMap(([endedId, raw]) => {
			const record = asRecord(raw);
			const nextAgentId = record?.nextAgentId;
			return typeof nextAgentId === "string" && nextAgentId.length > 0
				? [
						[
							endedId,
							{
								nextAgentId,
								...(record?.nameAwaited === true
									? { nameAwaited: true as const }
									: {}),
							},
						],
					]
				: [];
		}),
	);
}

/** Which Agent went on with each ended Agent's conversation, once its Host
 * proved it. It is how this app tells news from what it already acted on: a
 * name moves once, and a person who opens an ended record after that wants to
 * read that record. It says nothing about who runs the conversation now. The
 * main window writes it; the others read it. */
export const useContinuedConversations = create<{
	readonly continued: ContinuedConversationsByEndedAgent;
}>()(
	persist(
		() => ({ continued: {} as ContinuedConversationsByEndedAgent }),
		{
			name: STORAGE_KEY,
			version: 1,
			storage: createReferenceAwareLocalStorage(),
			merge: (persisted, current) => ({
				...current,
				continued: normalizeContinued(asRecord(persisted)?.continued),
			}),
		},
	),
);

if (typeof window !== "undefined") {
	window.addEventListener("storage", (event) => {
		if (event.key === STORAGE_KEY) {
			void useContinuedConversations.persist.rehydrate();
		}
	});
}

/** Records that `nextId` goes on after each of `endedIds`. An Agent that goes
 * on is no longer one that ended, so going back to an earlier Agent leaves no
 * loop. Records of Agents that are gone are dropped, and one whose next Agent
 * is gone passes to `nextId`. */
export function recordContinuation(
	endedIds: Iterable<string>,
	nextId: string,
	knownAgentIds: ReadonlySet<string>,
	awaitsName: (agentId: string) => boolean,
): void {
	const { continued } = useContinuedConversations.getState();
	const next: Record<string, ContinuedConversation> = {};
	for (const [endedId, record] of Object.entries(continued)) {
		if (endedId !== nextId && knownAgentIds.has(endedId)) next[endedId] = record;
	}
	for (const endedId of endedIds) {
		const known = next[endedId];
		if (
			known &&
			knownAgentIds.has(known.nextAgentId) &&
			(known.nextAgentId !== nextId || !known.nameAwaited)
		) {
			continue;
		}
		next[endedId] = {
			nextAgentId: nextId,
			...(awaitsName(endedId) ? { nameAwaited: true as const } : {}),
		};
	}
	if (JSON.stringify(next) !== JSON.stringify(continued)) {
		useContinuedConversations.setState({ continued: next });
	}
}
