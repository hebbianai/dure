// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";
import { useContinuedConversations } from "@/lib/sessions/recovery/continuedConversations";

const KEY = "agent-ide-continued-conversations";

describe("continued conversations in several running windows", () => {
	beforeEach(async () => {
		localStorage.clear();
		await useContinuedConversations.persist.rehydrate();
	});

	it("knows what the main window recorded without a reload", async () => {
		const continued = { "agent-ended": { nextAgentId: "agent-next" } };
		localStorage.setItem(KEY, JSON.stringify({ state: { continued }, version: 1 }));
		window.dispatchEvent(new StorageEvent("storage", { key: KEY }));
		await vi.waitFor(() =>
			expect(useContinuedConversations.getState().continued).toEqual(continued),
		);
	});
});
