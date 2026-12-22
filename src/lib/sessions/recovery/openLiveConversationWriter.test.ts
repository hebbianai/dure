import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
	openLiveConversationWriter,
	type OpenLiveConversationWriterDeps,
} from "./openLiveConversationWriter";
import { useStore } from "@/store";
import { agentFixture, managedBindingFixture } from "@/test/agentFixtures";

function makeDeps(
	overrides: Partial<OpenLiveConversationWriterDeps> = {},
): OpenLiveConversationWriterDeps {
	return {
		readWriter: vi.fn(async () => ({
			sessionId: "session-live",
			workspaceId: "workspace-1",
		})),
		readSessionAgentId: vi.fn(async () => "agent-live"),
		listUnlistedAgent: vi.fn(async () => true),
		findExistingPane: vi.fn(() => undefined),
		navigateToPanel: vi.fn(),
		openAgentPanelOnDesktop: vi.fn(),
		...overrides,
	};
}

describe("openLiveConversationWriter (#253)", () => {
	beforeEach(() => {
		useStore.setState({
			agents: [],
			activeSpaceId: "desktop-1",
		});
	});

	afterEach(() => {
		useStore.setState({ agents: [] });
	});

	it("resolves an unlisted live holder through native_session.resolve and opens its pane", async () => {
		const unlistedHolder = agentFixture({
			id: "agent-live",
			provider: "claude",
			sessionId: "session-live",
			conversationId: "conv-123",
			runtimeBinding: managedBindingFixture({
				sessionId: "session-live",
				workspaceId: "workspace-1",
			}),
		});
		const deps = makeDeps({
			listUnlistedAgent: vi.fn(async (_agentId, options) => {
				expect(
					options.accepts({
						interactionProfile: "native_cli",
						sessionId: "session-live",
						providerId: "claude",
						providerConversationRef: "conv-123",
					} as never),
				).toBe(true);
				useStore.setState({ agents: [unlistedHolder] });
				return true;
			}),
		});

		const opened = await openLiveConversationWriter(
			{ providerId: "claude", conversationId: "conv-123" },
			deps,
		);
		expect(opened).toBe(true);
		expect(deps.readSessionAgentId).toHaveBeenCalledWith(
			"session-live",
			"workspace-1",
		);
		expect(deps.openAgentPanelOnDesktop).toHaveBeenCalledWith(
			"desktop-1",
			unlistedHolder,
		);
		expect(deps.navigateToPanel).not.toHaveBeenCalled();
	});

	it("focuses an existing pane when the live holder is already open", async () => {
		const holder = agentFixture({
			id: "agent-live",
			provider: "claude",
			sessionId: "session-live",
			runtimeBinding: managedBindingFixture({
				sessionId: "session-live",
				workspaceId: "workspace-1",
			}),
		});
		useStore.setState({ agents: [holder] });
		const deps = makeDeps({
			findExistingPane: vi.fn(() => ({
				desktopId: "desktop-2",
				panelId: "pane-live",
			})),
		});

		const opened = await openLiveConversationWriter(
			{ providerId: "claude", conversationId: "conv-123" },
			deps,
		);
		expect(opened).toBe(true);
		expect(deps.readSessionAgentId).not.toHaveBeenCalled();
		expect(deps.navigateToPanel).toHaveBeenCalledWith("desktop-2", "pane-live");
		expect(deps.openAgentPanelOnDesktop).not.toHaveBeenCalled();
	});

	it("returns false when no live writer exists or the backend cannot resolve a unique owner", async () => {
		const noWriter = makeDeps({ readWriter: vi.fn(async () => null) });
		expect(
			await openLiveConversationWriter(
				{ providerId: "claude", conversationId: "conv-123" },
				noWriter,
			),
		).toBe(false);

		const unknownOwner = makeDeps({
			readSessionAgentId: vi.fn(async () => undefined),
		});
		expect(
			await openLiveConversationWriter(
				{ providerId: "claude", conversationId: "conv-123" },
				unknownOwner,
			),
		).toBe(false);
	});
});
