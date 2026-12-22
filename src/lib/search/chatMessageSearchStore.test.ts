import { afterEach, describe, expect, it } from "vitest";
import { useChatMessageSearchStore } from "@/lib/search/chatMessageSearchStore";

afterEach(() => {
	useChatMessageSearchStore.getState().clear();
});

describe("chatMessageSearchStore", () => {
	it("saves and restores search place, and clears immediately when account scope changes", () => {
		const store = useChatMessageSearchStore.getState();
		store.save({
			query: "? ECONNREFUSED",
			selectedItemId: "message:local:s1:t1:5:m5",
			selectedIndex: 2,
			scrollTop: 140,
			messageItems: [],
			unsearched: [],
			accountScopeKey: "account-a",
		});

		expect(useChatMessageSearchStore.getState().saved?.selectedIndex).toBe(2);
		useChatMessageSearchStore.getState().reconcileAccountScope("account-a");
		expect(useChatMessageSearchStore.getState().saved?.selectedIndex).toBe(2);

		useChatMessageSearchStore.getState().reconcileAccountScope("account-b");
		expect(useChatMessageSearchStore.getState().saved).toBeNull();
	});
});
