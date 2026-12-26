// @vitest-environment jsdom

import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAgentLaunchSelectionView } from "@/components/panels/useAgentLaunchSelectionView";
import { useAgentLaunchActions } from "@/lib/agents/agentLaunchActions";
import { useStore } from "@/store";
import {
	agentFixture,
	managedBindingFixture,
	stopFenceFixture,
} from "@/test/agentFixtures";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";

const mocks = vi.hoisted(() => ({
	inspect: vi.fn(),
	inspectExact: vi.fn(),
	transition: vi.fn(),
}));
vi.mock("@/lib/ipc/dureBackend", async (original) => ({
	...(await original<typeof import("@/lib/ipc/dureBackend")>()),
	assertDureBackendRouteAuthority: vi.fn(),
}));
vi.mock("@/lib/ipc/dureAgentRuntime", async (original) => {
	const { inspectChangeOver } = await import("@/test/dureAgentRuntimeFixtures");
	return {
		...(await original<typeof import("@/lib/ipc/dureAgentRuntime")>()),
		createDureAgentRuntimeClient: () => ({
			inspect: mocks.inspect,
			inspectExact: mocks.inspectExact,
			inspectChange: inspectChangeOver(mocks.inspectExact),
			transition: mocks.transition,
		}),
	};
});

const project = {
	id: "project-1",
	name: "Project",
	path: "/repo",
	kind: "local" as const,
	isRepo: true,
};
const agent = agentFixture({
	id: "agent-1",
	projectId: project.id,
	worktreePath: "/repo/.worktrees/agent-1",
	sessionId: "session-1",
	runtimeBinding: managedBindingFixture({
		sessionId: "session-1",
		workspaceId: "workspace-1",
		backendProfileId: "local",
	}),
	executionProfile: { kind: "provider_default" },
	conversationId: "conversation-1",
});
const running = {
	state: "stable" as const,
	backend: { id: "dure-local", generation: "generation-1" },
	backendProfileId: "local",
	routeAuthority: testDureBackendRouteAuthority("dure-local", "generation-1"),
	agentId: agent.id,
	selectionRevision: 2,
	providerId: "codex" as const,
	executionProfile: { kind: "provider_default" as const },
	providerConversationRef: "conversation-1",
	interactionProfile: "native_cli" as const,
	sessionId: "session-1",
	workspaceId: "workspace-1",
	launchIdempotencyKey: "launch-1",
	stopFence: stopFenceFixture(),
	launchSelection: {
		model: "gpt-5.6-sol",
		effort: "high",
		permissionMode: "auto_edit" as const,
	},
};

const useView = (options: Parameters<typeof useAgentLaunchSelectionView>[2]) =>
	useAgentLaunchSelectionView(
		useStore((state) => state.agents[0]),
		agent.id,
		options,
	).launchSelection;
/** Work's box, which no pane of the agent stands behind. */
const renderBox = () =>
	renderHook(() => useView({ backendProfileId: "local" }));
const renderPane = () =>
	renderHook(() => useView({ paneId: "agent:agent-1" }));

describe("useAgentLaunchSelectionView", () => {
	beforeEach(() => {
		vi.resetAllMocks();
		useStore.setState({
			projects: [project],
			agents: [agent],
			accounts: [],
			sshHosts: [],
			agentActivity: { [agent.id]: "waiting" },
			agentRuntimeLaunchPresentation: {},
		});
	});
	afterEach(() => {
		cleanup();
		expect(useAgentLaunchActions.getState()).toEqual({});
	});

	it("reads the settings of a terminal agent that has no pane, and changes nothing else of it", async () => {
		mocks.inspect.mockResolvedValue(running);
		const box = renderBox();
		await waitFor(() =>
			expect(box.result.current).toMatchObject({
				loaded: true,
				...running.launchSelection,
			}),
		);
		expect(box.result.current.paneId).toBeUndefined();
		expect(mocks.inspect).toHaveBeenCalledOnce();
		expect(useStore.getState().agents).toEqual([agent]);
		expect(useStore.getState().agentActivity[agent.id]).toBe("waiting");
	});

	it("shows one pick in the box and the pane alike, and starts the agent with it", async () => {
		mocks.inspect.mockResolvedValue(running);
		const picked = { ...running.launchSelection, effort: "max" };
		let commit!: (value: unknown) => void;
		mocks.transition.mockReturnValue(
			new Promise((resolve) => {
				commit = resolve;
			}),
		);
		const box = renderBox();
		const pane = renderPane();
		await waitFor(() => expect(pane.result.current.effort).toBe("high"));

		act(() => {
			void box.result.current.switchSelection((source) => ({
				...source,
				effort: "max",
			}));
		});
		expect(box.result.current.switching).toBe(true);
		expect(pane.result.current.switching).toBe(true);
		await waitFor(() => expect(mocks.transition).toHaveBeenCalledOnce());
		expect(mocks.transition).toHaveBeenCalledWith(
			expect.objectContaining({
				agentId: agent.id,
				expectedSourceRevision: 2,
				targetLaunchSelection: picked,
				sourceStopPolicy: "preserve",
			}),
		);

		await act(async () =>
			commit({ ...running, selectionRevision: 3, launchSelection: picked }),
		);
		for (const surface of [box, pane])
			await waitFor(() =>
				expect(surface.result.current).toMatchObject({
					effort: "max",
					selectionRevision: 3,
					switching: false,
					error: null,
				}),
			);
	});

	it("shows a failed pick on both, until either dismisses it", async () => {
		mocks.inspect.mockResolvedValue(running);
		mocks.transition.mockRejectedValue(new Error("no such model"));
		mocks.inspectExact.mockRejectedValue(new Error("backend unavailable"));
		const box = renderBox();
		const pane = renderPane();
		await waitFor(() => expect(box.result.current.loaded).toBe(true));

		await act(async () => {
			await pane.result.current.switchSelection((source) => ({
				...source,
				model: "gone",
			}));
		});
		expect(box.result.current.error).toBe("no such model");
		expect(pane.result.current.error).toBe("no such model");
		act(() => box.result.current.dismissError());
		expect(pane.result.current.error).toBeNull();
	});

	it("says where the settings can't be read, and reads them again when asked", async () => {
		mocks.inspect
			.mockRejectedValueOnce(new Error("backend unavailable"))
			.mockResolvedValueOnce(running);
		const box = renderBox();
		await waitFor(() => expect(box.result.current.hydrationError).toBe(true));
		act(() => box.result.current.retryHydration());
		await waitFor(() =>
			expect(box.result.current).toMatchObject({
				loaded: true,
				hydrationError: false,
				model: "gpt-5.6-sol",
			}),
		);
	});

	it("reads nothing where the surface offers no settings, or from a pane", () => {
		renderHook(() => useView({ backendProfileId: "local", enabled: false }));
		renderPane();
		expect(mocks.inspect).not.toHaveBeenCalled();
	});
});
