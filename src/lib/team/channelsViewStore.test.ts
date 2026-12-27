import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { CHOICE_WAITS_MS, useChannelsView } from "@/lib/team/channelsViewStore";
import { conversationKey } from "@/lib/team/teamModel";

const C = conversationKey("o", "c");

beforeEach(() => {
	vi.useFakeTimers();
	useChannelsView.setState({ messageJump: null });
});
afterEach(() => vi.useRealTimers());

describe("a message the person asks to see", () => {
	it("is another request each time, also for the same message", () => {
		const { goToMessage } = useChannelsView.getState();
		goToMessage(C, 4);
		const first = useChannelsView.getState().messageJump;
		expect(first).toMatchObject({ conversation: C, seq: 4, focusStays: false });
		goToMessage(C, 4);
		const second = useChannelsView.getState().messageJump;
		expect(second).toMatchObject({ conversation: C, seq: 4 });
		expect(second?.id).not.toBe(first?.id);
		// Asked for by someone who is writing.
		goToMessage(C, 4, { focusStays: true });
		expect(useChannelsView.getState().messageJump).toMatchObject({ seq: 4, focusStays: true });
	});

	it("is done with once shown, and not the one asked since", () => {
		const { goToMessage, clearMessageJump } = useChannelsView.getState();
		goToMessage(C, 4);
		const shown = useChannelsView.getState().messageJump?.id ?? -1;
		goToMessage(C, 9);
		clearMessageJump(shown);
		expect(useChannelsView.getState().messageJump).toMatchObject({ seq: 9 });
		clearMessageJump(useChannelsView.getState().messageJump?.id ?? -1);
		expect(useChannelsView.getState().messageJump).toBeNull();
	});

	it("is let go when no timeline shows it in time, and not one asked later", () => {
		const { goToMessage } = useChannelsView.getState();
		goToMessage(C, 4);
		vi.advanceTimersByTime(CHOICE_WAITS_MS - 1);
		expect(useChannelsView.getState().messageJump).toMatchObject({ seq: 4 });
		goToMessage(C, 9);
		vi.advanceTimersByTime(1);
		expect(useChannelsView.getState().messageJump).toMatchObject({ seq: 9 });
		vi.advanceTimersByTime(CHOICE_WAITS_MS);
		expect(useChannelsView.getState().messageJump).toBeNull();
	});
});
