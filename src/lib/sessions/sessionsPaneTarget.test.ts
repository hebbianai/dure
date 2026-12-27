import { beforeEach, describe, expect, it, vi } from "vitest";
import {
	openConversationInSessions,
	useSessionsPaneTargetStore,
} from "@/lib/sessions/sessionsPaneTarget";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";

const target = {
	provider: "claude" as const,
	conversationId: "conv-held-1",
	sessionId: "session-held-1",
	workspaceId: "workspace-1",
};

beforeEach(() => {
	useSessionsPaneTargetStore.setState({ target: null });
	useWindowSidebarStore.setState({ open: false, tab: "work" });
});

describe("openConversationInSessions (#2415)", () => {
	it("focuses the Sessions tab and records the target in a full window", async () => {
		const emitToMain = vi.fn(async () => {});
		const focusMain = vi.fn(async () => {});
		await openConversationInSessions(target, {
			isFullWindow: () => true,
			emitToMain,
			focusMain,
		});
		expect(useWindowSidebarStore.getState()).toMatchObject({
			open: true,
			tab: "recovery",
		});
		expect(useSessionsPaneTargetStore.getState().target).toMatchObject(target);
		expect(emitToMain).not.toHaveBeenCalled();
		expect(focusMain).not.toHaveBeenCalled();
	});

	it("delegates to the main window from a secondary window", async () => {
		const emitToMain = vi.fn(async () => {});
		const focusMain = vi.fn(async () => {});
		await openConversationInSessions(target, {
			isFullWindow: () => false,
			emitToMain,
			focusMain,
		});
		expect(emitToMain).toHaveBeenCalledWith(target);
		expect(focusMain).toHaveBeenCalledOnce();
		expect(useSessionsPaneTargetStore.getState().target).toBeNull();
	});
});
