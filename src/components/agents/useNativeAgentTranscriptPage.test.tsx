// @vitest-environment jsdom

import { act, cleanup, renderHook } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { WorkspaceRuntimeProvider } from "@/components/workspace/WorkspaceRuntimeContext";
import { nativeTranscriptReads } from "@/lib/agents/chat/nativeTranscriptReads";
import { TerminalPresentationRoleStore } from "@/lib/terminal/presentation/terminalPresentationRoleStore";
import { useNativeAgentTranscriptPage } from "./useNativeAgentTranscriptPage";

vi.mock("@/lib/ipc/conversations", () => ({
	readProviderConversationTranscript: () => new Promise(() => {}),
	followProviderConversationTranscript: () => new Promise(() => {}),
}));

const source = {
	kind: "local" as const,
	agentId: "agent-1",
	provider: "claude" as const,
	conversationId: "conversation-1",
};

function setDocumentVisibility(state: "visible" | "hidden") {
	Object.defineProperty(document, "visibilityState", {
		configurable: true,
		get: () => state,
	});
	document.dispatchEvent(new Event("visibilitychange"));
}

/** A conversation view in a pane of a Space that is or is not on screen. */
function renderView(initial: {
	spaceActive: boolean;
	shown?: boolean;
	working?: boolean;
	busy?: boolean;
}) {
	const roles = new TerminalPresentationRoleStore();
	let spaceActive = initial.spaceActive;
	const wrapper = ({ children }: { children: ReactNode }) => (
		<WorkspaceRuntimeProvider
			desktopId="space-1"
			active={spaceActive}
			presentationRoleStore={roles}
			commitLayout={() => true}
		>
			{children}
		</WorkspaceRuntimeProvider>
	);
	const props = (shown: boolean, working: boolean) => ({
		source,
		ownerKey: "owner",
		snapshot: undefined,
		terminalEpoch: "epoch-1",
		turnCompletedCount: "1",
		working,
		busy: initial.busy ?? working,
		shown,
	});
	const view = renderHook(
		({ shown, working }: { shown: boolean; working: boolean }) =>
			useNativeAgentTranscriptPage(props(shown, working)),
		{
			wrapper,
			initialProps: {
				shown: initial.shown ?? true,
				working: initial.working ?? true,
			},
		},
	);
	return {
		...view,
		setSpaceActive(active: boolean) {
			spaceActive = active;
			view.rerender({
				shown: initial.shown ?? true,
				working: initial.working ?? true,
			});
		},
	};
}

describe("useNativeAgentTranscriptPage", () => {
	let release: () => void;
	const stops: Array<ReturnType<typeof vi.fn>> = [];
	beforeEach(() => {
		release = nativeTranscriptReads.retain("owner");
		vi.spyOn(nativeTranscriptReads, "follow").mockImplementation(() => {
			const stop = vi.fn();
			stops.push(stop);
			return stop;
		});
		setDocumentVisibility("visible");
	});
	afterEach(() => {
		cleanup();
		release();
		stops.length = 0;
		vi.restoreAllMocks();
		setDocumentVisibility("visible");
	});

	it("follows a working agent only while its Space is on screen", () => {
		const view = renderView({ spaceActive: false });
		// An occluded or warm Space's pane follows nothing.
		expect(nativeTranscriptReads.follow).not.toHaveBeenCalled();

		act(() => view.setSpaceActive(true));
		expect(nativeTranscriptReads.follow).toHaveBeenCalledTimes(1);
		expect(nativeTranscriptReads.follow).toHaveBeenCalledWith("owner", {
			provider: "claude",
			conversationId: "conversation-1",
		});

		act(() => view.setSpaceActive(false));
		expect(stops[0]).toHaveBeenCalledTimes(1);
	});

	it("follows nothing from a background tab, a hidden window or an idle agent", () => {
		renderView({ spaceActive: true, shown: false });
		cleanup();
		renderView({ spaceActive: true, working: false });
		cleanup();
		expect(nativeTranscriptReads.follow).not.toHaveBeenCalled();

		renderView({ spaceActive: true });
		expect(nativeTranscriptReads.follow).toHaveBeenCalledTimes(1);
		act(() => setDocumentVisibility("hidden"));
		expect(stops[0]).toHaveBeenCalledTimes(1);
	});

	it("follows an agent whose ended turn left work running (#2886)", () => {
		// The turn reads as over, yet Claude Code can run a queued message as
		// a turn the Host sees no start of: what it writes still shows.
		renderView({ spaceActive: true, working: false, busy: true });
		expect(nativeTranscriptReads.follow).toHaveBeenCalledTimes(1);
	});
});
