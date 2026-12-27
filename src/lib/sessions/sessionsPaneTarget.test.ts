import { beforeEach, describe, expect, it, vi } from "vitest";
import {
	openConversationInSessions,
	openConversationInWorkImporter,
	useSessionsPaneTargetStore,
} from "@/lib/sessions/sessionsPaneTarget";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { useWorkImportSessionStore } from "@/lib/work/workImportSessionStore";

const target = {
	provider: "claude" as const,
	conversationId: "conv-held-1",
	sessionId: "session-held-1",
	workspaceId: "workspace-1",
};

beforeEach(() => {
	useSessionsPaneTargetStore.setState({ target: null });
	useWorkImportSessionStore.setState({ open: false, initialQuery: "", nonce: 0 });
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

describe("openConversationInWorkImporter (#4620)", () => {
	it("opens Work's import dialog pre-filtered to the held conversation ID in a full window", async () => {
		const emitToMain = vi.fn(async () => {});
		const focusMain = vi.fn(async () => {});
		await openConversationInWorkImporter(target, {
			isFullWindow: () => true,
			emitToMain,
			focusMain,
		});
		expect(useWorkImportSessionStore.getState()).toMatchObject({
			open: true,
			initialQuery: target.conversationId,
		});
		expect(useWindowSidebarStore.getState().tab).toBe("work");
		expect(emitToMain).not.toHaveBeenCalled();
		expect(focusMain).not.toHaveBeenCalled();
	});

	it("delegates with destination='work' to the main window from a secondary window", async () => {
		const emitToMain = vi.fn(async () => {});
		const focusMain = vi.fn(async () => {});
		await openConversationInWorkImporter(target, {
			isFullWindow: () => false,
			emitToMain,
			focusMain,
		});
		expect(emitToMain).toHaveBeenCalledWith({ ...target, destination: "work" });
		expect(focusMain).toHaveBeenCalledOnce();
		expect(useWorkImportSessionStore.getState().open).toBe(false);
	});
});
