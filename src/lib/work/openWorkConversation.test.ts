import { beforeEach, describe, expect, it, vi } from "vitest";

const { bringWindowForward, openTeamConversation, workPreviewOn } = vi.hoisted(
	() => ({
		bringWindowForward: vi.fn(async () => {}),
		openTeamConversation: vi.fn(),
		workPreviewOn: vi.fn(() => true),
	}),
);
vi.mock("@/lib/workspace/window/bringWindowForward", () => ({
	bringWindowForward,
}));
vi.mock("@/lib/team/openTeamConversation", () => ({ openTeamConversation }));
vi.mock("@/lib/work/workPreview", () => ({ workPreviewOn }));

import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { openWorkConversation } from "@/lib/work/openWorkConversation";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { NEW_AGENT_DRAFT } from "@/lib/work/newAgentDraft";
import { draftAt, useComposerDrafts } from "@/lib/team/composerDrafts";

const place = { organization: "org-personal", conversation: "cnv-agent" };

beforeEach(() => {
	bringWindowForward.mockClear();
	openTeamConversation.mockClear();
	workPreviewOn.mockReturnValue(true);
	useWorkConversationStore.setState({
		selected: "local\nother",
		opening: null,
		compose: null,
	});
	useWorkNewStore.setState({ open: false });
	useWindowSidebarStore.getState().setTab("spaces");
});

describe("openWorkConversation (#3105, #3098)", () => {
	it("focuses only the exact requested reply composer and keeps that request through selection", async () => {
		await openWorkConversation(place, { focusComposer: true });
		useWorkConversationStore.getState().select("backend\nagent");
		expect(useWorkConversationStore.getState().compose).toEqual(place);
		useWorkConversationStore.getState().composerFocused({ ...place, organization: "another-backend" });
		expect(useWorkConversationStore.getState().compose).toEqual(place);
		useWorkConversationStore.getState().composerFocused(place);
		expect(useWorkConversationStore.getState().compose).toBeNull();
	});
	it("does not ask for composer focus during ordinary navigation", async () => {
		await openWorkConversation(place);
		expect(useWorkConversationStore.getState().compose).toBeNull();
	});
	it("leaves New for the requested conversation while retaining its draft", async () => {
		useWorkNewStore.setState({ open: true });
		useComposerDrafts
			.getState()
			.change(NEW_AGENT_DRAFT, () => ({ body: "Keep this draft" }));
		await openWorkConversation(place);
		expect(useWorkNewStore.getState().open).toBe(false);
		expect(draftAt(useComposerDrafts.getState(), NEW_AGENT_DRAFT).body).toBe(
			"Keep this draft",
		);
		expect(useWorkConversationStore.getState().opening).toEqual({
			...place,
			fresh: true,
		});
	});
	it("brings this window forward on Work, asking for the conversation by place", async () => {
		const target = { kind: "work" as const, windowLabel: "main", ...place };
		await openWorkConversation(target);
		expect(bringWindowForward).toHaveBeenCalledTimes(1);
		expect(useWindowSidebarStore.getState().tab).toBe("work");
		expect(useWorkConversationStore.getState().opening).toEqual({
			...place,
			fresh: true,
		});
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
