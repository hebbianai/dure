import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";

const place = { organization: "org-personal", conversation: "cnv-agent" };

beforeEach(() => {
	vi.useFakeTimers();
	useWorkConversationStore.setState({ selected: null, opening: null });
});
afterEach(() => vi.useRealTimers());

describe("a Work conversation asked for by place (#3105)", () => {
	it("is fresh for a while, then waits only for a list that is still read", () => {
		useWorkConversationStore.getState().open(place);
		expect(useWorkConversationStore.getState().opening).toEqual({ ...place, fresh: true });
		vi.advanceTimersByTime(9_999);
		expect(useWorkConversationStore.getState().opening?.fresh).toBe(true);
		vi.advanceTimersByTime(1);
		expect(useWorkConversationStore.getState().opening).toEqual({ ...place, fresh: false });
	});

	it("ends when a row is chosen, and a later ask is fresh on its own clock", () => {
		useWorkConversationStore.getState().open(place);
		useWorkConversationStore.getState().select("local\nagent");
		expect(useWorkConversationStore.getState()).toMatchObject({ selected: "local\nagent", opening: null });
		vi.advanceTimersByTime(6_000);
		useWorkConversationStore.getState().open(place);
		vi.advanceTimersByTime(6_000);
		// The first ask's clock ran out, not this one's.
		expect(useWorkConversationStore.getState().opening?.fresh).toBe(true);
	});
});
