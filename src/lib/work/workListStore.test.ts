// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";
import { useWorkListChoices } from "@/lib/work/workListStore";

const KEY = "agent-ide-work-list";

describe("the Work list's choices in several running windows", () => {
	beforeEach(async () => {
		localStorage.clear();
		await useWorkListChoices.persist.rehydrate();
	});

	it("shows what another window chose without a reload", async () => {
		const state = { sections: {}, hidden: { "local row-1": "m-1" }, unread: {}, folded: {} };
		localStorage.setItem(KEY, JSON.stringify({ state, version: 1 }));
		window.dispatchEvent(new StorageEvent("storage", { key: KEY }));
		await vi.waitFor(() => expect(useWorkListChoices.getState()).toEqual(state));
	});
});
