import { beforeEach, describe, expect, it } from "vitest";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { useChannelsView } from "@/lib/team/channelsViewStore";
import { openTeamConversation } from "@/lib/team/openTeamConversation";

beforeEach(() => {
	useWindowSidebarStore.getState().showSpaces();
	useChannelsView.setState({
		organization: null,
		conversations: new Map(),
		panel: { kind: "members" },
	});
});

describe("openTeamConversation", () => {
	it("shows Channels on the message's conversation", () => {
		openTeamConversation({
			organization: "org-harbor",
			conversation: "cnv-plans",
		});
		expect(useWindowSidebarStore.getState().tab).toBe("channels");
		const view = useChannelsView.getState();
		expect(view.organization).toBe("org-harbor");
		expect(view.conversations.get("org-harbor")).toBe("cnv-plans");
		expect(view.panel).toBeNull();
	});

	it("opens the thread of a reply", () => {
		openTeamConversation({
			organization: "org-harbor",
			conversation: "cnv-plans",
			thread: 9,
		});
		expect(useChannelsView.getState().panel).toEqual({
			kind: "thread",
			root: 9,
		});
	});
});
