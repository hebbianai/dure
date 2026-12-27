import { expect, it } from "vitest";
import { chatComposerSessionFixture } from "@/test/chatComposerSessionFixture";
import { hiddenChatSnapshotReader } from "./agentChatSessionView";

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
