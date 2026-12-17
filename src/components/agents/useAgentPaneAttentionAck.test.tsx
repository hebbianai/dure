// @vitest-environment jsdom
import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import {
	type AgentPaneAttentionApi,
	useAgentPaneAttentionAck,
} from "@/components/agents/useAgentPaneAttentionAck";

function paneApi() {
	let activeListener: (() => void) | undefined;
	let visibilityListener: (() => void) | undefined;
	const activeDispose = vi.fn();
	const visibilityDispose = vi.fn();
	const api: AgentPaneAttentionApi = {
		isActive: true,
		isVisible: true,
		onDidActiveChange: vi.fn((listener) => {
			activeListener = listener;
			return { dispose: activeDispose };
		}),
		onDidVisibilityChange: vi.fn((listener) => {
			visibilityListener = listener;
			return { dispose: visibilityDispose };
		}),
	};
	return {
		api,
		activeDispose,
		visibilityDispose,
		activeListener: () => activeListener,
		visibilityListener: () => visibilityListener,
	};
}

describe("useAgentPaneAttentionAck", () => {
	beforeEach(() => {
		// A new main window opens on Work; these cases act on the Spaces deck.
		useWindowSidebarStore.getState().setTab("spaces");
		useAgentAttention.setState({
			episodes: { "agent-1": 3 },
			acks: {},
			turns: {},
			readMarks: {},
		});
	});

	afterEach(() => {
		vi.restoreAllMocks();
	});

	it("acknowledges on focus and disposes both pane subscriptions", () => {
		const focus = vi.spyOn(document, "hasFocus").mockReturnValue(false);
		const pane = paneApi();
		const rendered = renderHook(() =>
			useAgentPaneAttentionAck("agent-1", pane.api),
		);
		expect(useAgentAttention.getState().acks["agent-1"]).toBeUndefined();

		focus.mockReturnValue(true);
		act(() => window.dispatchEvent(new Event("focus")));

		expect(useAgentAttention.getState().acks["agent-1"]).toBe(3);
		expect(pane.activeListener()).toBeTypeOf("function");
		expect(pane.visibilityListener()).toBeTypeOf("function");
		rendered.unmount();
		expect(pane.activeDispose).toHaveBeenCalledOnce();
		expect(pane.visibilityDispose).toHaveBeenCalledOnce();
	});

	it("reads the agent's turns through the newest one the pane shows, with or without an episode", () => {
		vi.spyOn(document, "hasFocus").mockReturnValue(true);
		const pane = paneApi();
		renderHook(() => useAgentPaneAttentionAck("agent-1", pane.api));
		expect(useAgentAttention.getState().readMarks).toEqual({});
		// The watcher's first reading of a new Host opens no episode.
		act(() =>
			useAgentAttention.setState({
				turns: { "agent-1": { terminalEpoch: "terminal-2", completed: 1 } },
			}),
		);
		expect(useAgentAttention.getState().readMarks).toEqual({
			"agent-1": { "terminal-2": 1 },
		});
	});

	it("leaves the episode unread behind the Work view and acknowledges on returning to Spaces", () => {
		vi.spyOn(document, "hasFocus").mockReturnValue(true);
		act(() => useWindowSidebarStore.getState().setTab("work"));
		const pane = paneApi();
		try {
			renderHook(() => useAgentPaneAttentionAck("agent-1", pane.api));
			act(() => window.dispatchEvent(new Event("focus")));
			expect(useAgentAttention.getState().acks["agent-1"]).toBeUndefined();

			act(() => useWindowSidebarStore.getState().showSpaces());
			expect(useAgentAttention.getState().acks["agent-1"]).toBe(3);
		} finally {
			act(() => useWindowSidebarStore.getState().setTab("spaces"));
		}
	});
});
