import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { CHOICE_WAITS_MS, useChannelsView } from "@/lib/team/channelsViewStore";
import { openTeamConversation } from "@/lib/team/openTeamConversation";
import { conversationKey } from "@/lib/team/teamModel";

const plans = conversationKey("org-harbor", "cnv-plans");
const reply = {
	organization: "org-harbor",
	conversation: "cnv-plans",
	thread: 9,
};

beforeEach(() => {
	useWindowSidebarStore.getState().showSpaces();
	useChannelsView.setState(useChannelsView.getInitialState(), true);
});

afterEach(() => {
	vi.useRealTimers();
});

describe("openTeamConversation", () => {
	it("shows Channels and chooses the message's conversation by its workspace and id", () => {
		openTeamConversation({
			organization: "org-harbor",
			conversation: "cnv-plans",
		});
		expect(useWindowSidebarStore.getState().tab).toBe("channels");
		expect(useChannelsView.getState().awaited).toEqual({
			organization: "org-harbor",
			conversation: plans,
		});
	});

	it("opens the thread of a reply once the view shows its conversation", () => {
		openTeamConversation(reply);
		expect(useChannelsView.getState().panel).toBeNull();
		useChannelsView.getState().stay("org-harbor", plans);
		expect(useChannelsView.getState().panel).toEqual({
			kind: "thread",
			conversation: plans,
			root: 9,
		});
	});

	it("opens the thread at once where its conversation is on screen", () => {
		useChannelsView.getState().stay("org-harbor", plans);
		openTeamConversation(reply);
		expect(useChannelsView.getState().panel).toEqual({
			kind: "thread",
			conversation: plans,
			root: 9,
		});
	});

	it("opens no thread when the person chose something else first", () => {
		openTeamConversation(reply);
		useChannelsView
			.getState()
			.selectConversation(conversationKey("org-harbor", "cnv-other"));
		useChannelsView.getState().stay("org-harbor", plans);
		expect(useChannelsView.getState().panel).toBeNull();
	});

	it("opens no thread when its conversation shows only after the view stopped waiting", () => {
		vi.useFakeTimers();
		openTeamConversation(reply);
		vi.advanceTimersByTime(CHOICE_WAITS_MS);
		expect(useChannelsView.getState().awaited).toBeNull();
		useChannelsView.getState().stay("org-harbor", plans);
		expect(useChannelsView.getState().panel).toBeNull();
	});
});
