import { expect, it } from "vitest";
import { chatComposerSessionFixture } from "@/test/chatComposerSessionFixture";
import {
	hiddenChatSnapshotReader,
	settledAgentChatSnapshot,
} from "./agentChatSessionView";
import { contextUsage } from "./contextUsage";

it("publishes evidence leaving the retained tail and preserves the next action change", () => {
	const initial = chatComposerSessionFixture("codex");
	const page = initial.page!;
	const evidence = page.rows[0]!;
	const cursor = { epoch: page.finalCursor.epoch, sequence: 2 };
	const answer = {
		cursor,
		item: {
			...evidence.item,
			itemId: "answer",
			body: { type: "reasoning" as const, text: "Checking" },
		},
	};
	let current = initial;
	const read = hiddenChatSnapshotReader(() => current);
	expect(read()).toBe(initial);
	current = {
		...initial,
		page: { ...page, rows: [evidence, answer], finalCursor: cursor },
	};
	expect(read()).toBe(initial);
	expect(read()).toBe(initial);
	current = {
		...current,
		page: { ...page, rows: [answer], finalCursor: cursor },
	};
	expect(read()).toBe(current);
	current = { ...current, sending: true };
	expect(read()).toBe(current);
});

it.each([1, 100, 128])(
	"keeps a hidden Chat's context through 300 tool rows read in batches of %i",
	(batch) => {
		const initial = chatComposerSessionFixture("codex");
		const page = initial.page!;
		const first = page.rows[0]!;
		first.item.body = {
			type: "provider_evidence",
			namespace: "provider.codex",
			kind: "context_usage",
			value: { usedTokens: 124_000, capacityTokens: 200_000 },
		};
		let current = settledAgentChatSnapshot(undefined, {
			...initial,
			page: { ...page, liveText: [] },
		});
		const read = hiddenChatSnapshotReader(() => current);
		let shown = read();
		const usage = (
			snapshot: typeof current,
			previous?: ReturnType<typeof contextUsage>,
		) =>
			contextUsage(
				{ ...snapshot, draftIdentity: initial.draftIdentity },
				undefined,
				previous,
			);
		let kept = usage(shown);
		expect(kept?.percent).toBe(62);
		let publishes = 0;
		const rows = [first];
		for (let sequence = 2; sequence <= 301; sequence++) {
			const cursor = { ...first.cursor, sequence };
			const id = String(sequence);
			rows.push({
				cursor,
				item: {
					...first.item,
					itemId: id,
					body: {
						type: "tool",
						toolCallId: id,
						name: "Read",
						state: "completed",
						input: null,
						output: null,
					},
				},
			});
			if ((sequence - 1) % batch && sequence !== 301) continue;
			current = settledAgentChatSnapshot(current, {
				...initial,
				page: {
					...page,
					rows: rows.slice(-128),
					finalCursor: cursor,
					liveText: [],
				},
			});
			const next = read();
			if (next !== shown) {
				publishes++;
				shown = next;
				kept = usage(shown, kept);
			}
		}
		// Revealing the pane reads the controller directly.
		const visible = usage(current, kept);
		expect(visible?.percent).toBe(62);
		// The only publish is the evidence leaving the tail.
		expect(publishes).toBe(1);

		// A genuinely missing page could have contained a compaction.
		const cursor = { ...first.cursor, sequence: 500 };
		const afterGap = settledAgentChatSnapshot(current, {
			...initial,
			page: {
				...page,
				liveText: [],
				rows: [{ ...rows[300]!, cursor }],
				finalCursor: cursor,
			},
		});
		expect(usage(afterGap, visible)).toBeUndefined();
	},
);
