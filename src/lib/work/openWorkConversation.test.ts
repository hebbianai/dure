import { beforeEach, describe, expect, it, vi } from "vitest";

const { bringWindowForward } = vi.hoisted(() => ({
	bringWindowForward: vi.fn(async () => {}),
}));
vi.mock("@/lib/workspace/window/bringWindowForward", () => ({ bringWindowForward }));

import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { openWorkConversation } from "@/lib/work/openWorkConversation";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";

const place = { organization: "org-personal", conversation: "cnv-agent" };

beforeEach(() => {
	bringWindowForward.mockClear();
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
	});
});
