import { describe, expect, it } from "vitest";
import type { AgentQueuedInputV1, AgentQueuedTurnStateV1, AgentTimelineRowV1 } from "./agentConversationTypes";
import { composerQueue } from "./composerQueue";

const queued: AgentQueuedInputV1[] = ["a", "b", "c", "d"].map((clientMessageId, sequence) => ({
	clientMessageId,
	sequence,
	preview: clientMessageId,
}));

function event(clientMessageId: string, sequence: number, state: AgentQueuedTurnStateV1): AgentTimelineRowV1 {
	return {
		cursor: { epoch: "timeline", sequence },
		item: {
			itemId: String(sequence),
			turnId: null,
			clientMessageId,
			providerMessageId: null,
			createdAtMs: sequence * 1000,
			body: { type: "queued_input", state },
		},
	};
}

describe("composer queue", () => {
	it("does not carry the wait over from an earlier admission of the same input", () => {
		const history = [event("a", 1, "queued"), event("a", 2, "canceled"), event("b", 3, "queued")];
		expect(composerQueue(queued, [], history).since).toBeUndefined();
		expect(composerQueue(queued, [], [...history, event("a", 4, "queued")]).since).toBe(3000);
	});

	it("keeps a notice actionable even if a retained edit has the same ID", () => {
		const notice: AgentQueuedInputV1 = {
			...queued[0]!,
			notice: { kind: "account_move", revision: "1" },
		};
		const { rows } = composerQueue([notice, ...queued.slice(1)], [queued[0]!]);
		expect(rows).toEqual([notice, ...queued.slice(1)]);
	});
});
