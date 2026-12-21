import { beforeEach, describe, expect, it, vi } from "vitest";

const { bringWindowForward, openTeamConversation, workPreviewOn } = vi.hoisted(() => ({
	bringWindowForward: vi.fn(async () => {}),
	openTeamConversation: vi.fn(),
	workPreviewOn: vi.fn(() => true),
}));
vi.mock("@/lib/workspace/window/bringWindowForward", () => ({ bringWindowForward }));
vi.mock("@/lib/team/openTeamConversation", () => ({ openTeamConversation }));
vi.mock("@/lib/work/workPreview", () => ({ workPreviewOn }));

import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { openWorkConversation } from "@/lib/work/openWorkConversation";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";

const place = { organization: "org-personal", conversation: "cnv-agent" };

beforeEach(() => {
	bringWindowForward.mockClear();
	openTeamConversation.mockClear();
	workPreviewOn.mockReturnValue(true);
	useWorkConversationStore.setState({ selected: "local\nother", opening: null });
	useWindowSidebarStore.getState().setTab("spaces");
});

describe("openWorkConversation (#3105, #3098)", () => {
	it("brings this window forward on Work, asking for the conversation by place", async () => {
		const target = { kind: "work" as const, windowLabel: "main", ...place };
		await openWorkConversation(target);
		expect(bringWindowForward).toHaveBeenCalledTimes(1);
		expect(useWindowSidebarStore.getState().tab).toBe("work");
		expect(useWorkConversationStore.getState().opening).toEqual({ ...place, fresh: true });
		expect(openTeamConversation).not.toHaveBeenCalled();
	});

	it("opens the same conversation in Channels while Work shows the old screen", async () => {
		workPreviewOn.mockReturnValue(false);
		await openWorkConversation(place);
		expect(bringWindowForward).toHaveBeenCalledTimes(1);
		expect(openTeamConversation).toHaveBeenCalledWith(place);
		expect(useWorkConversationStore.getState().opening).toBeNull();
		expect(useWindowSidebarStore.getState().tab).toBe("spaces");
	});
});
