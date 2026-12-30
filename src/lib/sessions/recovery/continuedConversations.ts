import { create } from "zustand";
import { persist } from "zustand/middleware";
import { asRecord } from "@/lib/payloadGuards";
import { clientStorage } from "@/lib/persistence/clientStorage";
import { createReferenceAwareLocalStorage } from "@/lib/persistence/persistStorage";

/** A conversation's name on its way from an ended Agent to the one that
 * continues it. */
export interface ConversationNameMove {
	readonly fromAgentId: string;
	readonly toAgentId: string;
	readonly title: string;
	/** What the ended record is called from now on. */
	readonly leftAs: string;
}

/** One continuation this app has acted on. */
interface ContinuedConversation {
	/** The Agent that went on. */
	readonly nextAgentId: string;
	/** Its name had not been read from its backend yet, so none moved. */
	readonly nameAwaited?: true;
	/** The name that moved, and what this record was left with. */
	readonly passedOn?: Pick<ConversationNameMove, "title" | "leftAs">;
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
			const passedOn = asRecord(record?.passedOn);
			return typeof nextAgentId === "string" && nextAgentId.length > 0
				? [
						[
							endedId,
							{
								nextAgentId,
								...(record?.nameAwaited === true
									? { nameAwaited: true as const }
									: {}),
								...(typeof passedOn?.title === "string" &&
								typeof passedOn.leftAs === "string"
									? {
											passedOn: {
												title: passedOn.title,
												leftAs: passedOn.leftAs,
											},
										}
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

/** Whether the app already acted on this Agent's continuation, as far as this
 * window knows or storage says: a window may not have heard yet of what the
 * main one wrote, and the main one's own last write may still be on its way. */
export function isKnownContinuation(endedAgentId: string): boolean {
	if (endedAgentId in useContinuedConversations.getState().continued) return true;
	try {
		const stored = asRecord(JSON.parse(clientStorage.getItem(STORAGE_KEY) ?? "null"));
		return endedAgentId in normalizeContinued(asRecord(stored?.state)?.continued);
	} catch {
		return false;
	}
}

/** Records that `nextId` goes on after each of `endedIds`. An Agent that goes
 * on is no longer one that ended, so going back to an earlier Agent leaves no
 * loop. Records of Agents that are gone are dropped, and one whose next Agent
 * is gone passes to `nextId`. `move` is the name that goes along. */
export function recordContinuation(
	endedIds: Iterable<string>,
	nextId: string,
	knownAgentIds: ReadonlySet<string>,
	awaitsName: (agentId: string) => boolean,
	move?: ConversationNameMove,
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
			...(known?.passedOn ? { passedOn: known.passedOn } : {}),
		};
	}
	const from = move && next[move.fromAgentId];
	if (from) {
		const { title, leftAs } = move;
		next[move.fromAgentId] = { ...from, passedOn: { title, leftAs } };
	}
	if (JSON.stringify(next) !== JSON.stringify(continued)) {
		useContinuedConversations.setState({ continued: next });
	}
}
