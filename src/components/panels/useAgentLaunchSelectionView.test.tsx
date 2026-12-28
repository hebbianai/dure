// @vitest-environment jsdom

import { act, cleanup, fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AgentLaunchSelectionControls } from "@/test/agentLaunchSelectionControls";
import { useAgentLaunchSelectionView } from "@/components/panels/useAgentLaunchSelectionView";
import { t } from "@/lib/i18n";
import { codexModelCatalog } from "@/test/providerModelCatalogFixtures";
import { useHoldLaunchPicks } from "@/components/panels/useHoldLaunchPicks";
import { useWorkLaunchSelection } from "@/components/work/useWorkLaunchSelection";
import { useAgentLaunchActions } from "@/lib/agents/agentLaunchActions";
import { recordAgentLaunchPresentation } from "@/lib/agents/terminalLaunchPresentation";
import type { BackendStart } from "@/lib/ipc/durePreviousBackend";
import {
	NO_PREVIOUS_BACKEND,
	usePreviousBackendStore,
} from "@/lib/platform/previousBackend";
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
			agentRuntimeRepair: {},
		});
	});
	afterEach(() => {
		cleanup();
		usePreviousBackendStore.setState({ shown: NO_PREVIOUS_BACKEND });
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

	const tellStart = (start: BackendStart | null) =>
		act(() =>
			usePreviousBackendStore.setState({
				shown: { ...NO_PREVIOUS_BACKEND, start },
			}),
		);
	const structured = agentFixture({
		...agent,
		runtimeBinding: undefined,
		interactionProfile: {
			schemaVersion: 1,
			kind: "structured_protocol",
			backendProfileId: "local",
			interactionSessionId: "interaction-1",
		},
	});

	it.each([
		["a terminal agent", agent],
		["a chat", structured],
	])("shows no failure of %s while the backend starts, and reads it again once it is up (#4418)", async (_, shown) => {
		useStore.setState({ agents: [shown] });
		tellStart("starting");
		mocks.inspect.mockRejectedValue(new Error("not started"));
		const box = renderBox();
		await act(async () => {});
		expect(mocks.inspect).toHaveBeenCalledOnce();
		expect(box.result.current).toMatchObject({
			loaded: false,
			hydrationError: false,
		});

		// Its start failed: that is said now, with the way to try again.
		tellStart("failed");
		expect(box.result.current.hydrationError).toBe(true);

		// A later attempt worked. Nobody pressed anything.
		mocks.inspect.mockReturnValue(new Promise(() => {}));
		tellStart("up");
		expect(mocks.inspect).toHaveBeenCalledTimes(2);
		expect(box.result.current.hydrationError).toBe(false);
	});

	it.each(["up", null] as const)("shows a refusal as a failure with the start %s", async (start) => {
		tellStart(start);
		mocks.inspect.mockRejectedValue(new Error("refused"));
		const box = renderBox();
		await waitFor(() =>
			expect(box.result.current.hydrationError).toBe(true),
		);
		expect(mocks.inspect).toHaveBeenCalledOnce();
	});

	it("leaves a server's failure alone while this computer's backend starts", async () => {
		tellStart("starting");
		useStore.setState({
			agents: [
				{
					...structured,
					interactionProfile: {
						...structured.interactionProfile!,
						backendProfileId: "server-1",
					},
				},
			],
		});
		mocks.inspect.mockRejectedValue(new Error("refused"));
		const box = renderHook(() => useView({ backendProfileId: "server-1" }));
		await waitFor(() =>
			expect(box.result.current.hydrationError).toBe(true),
		);
		tellStart("up");
		expect(mocks.inspect).toHaveBeenCalledOnce();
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

	it("still says why a pick failed when the person comes back to the agent", async () => {
		mocks.inspect.mockResolvedValue(running);
		mocks.transition.mockRejectedValue(new Error("no such model"));
		mocks.inspectExact.mockRejectedValue(new Error("backend unavailable"));
		const box = renderBox();
		await waitFor(() => expect(box.result.current.loaded).toBe(true));
		let pick!: Promise<unknown>;
		act(() => {
			pick = box.result.current.switchSelection((source) => ({
				...source,
				model: "gone",
			}));
		});
		box.unmount();
		await act(async () => {
			await pick;
		});
		const back = renderBox();
		expect(back.result.current.error).toBe("no such model");
		act(() => back.result.current.dismissError());
		expect(back.result.current.error).toBeNull();
	});

	it("holds the box's picks while the pane replaces the runtime", async () => {
		mocks.inspect.mockResolvedValue(running);
		const pane = renderHook(
			({ replacing }) => useHoldLaunchPicks(agent, replacing),
			{ initialProps: { replacing: true } },
		);
		const box = renderHook(() => useWorkLaunchSelection(agent));
		await waitFor(() => expect(box.result.current.launch?.loaded).toBe(true));
		expect(box.result.current.busy).toBe(true);
		pane.rerender({ replacing: false });
		expect(box.result.current.busy).toBe(false);
	});

	it("reads once when another computer's agent with the same ID takes its place", async () => {
		mocks.inspect.mockResolvedValue(running);
		const box = renderBox();
		await waitFor(() => expect(box.result.current.loaded).toBe(true));
		await act(async () =>
			recordAgentLaunchPresentation(agent.id, {
				ownerKey: "another computer's",
				routeAuthority: testDureBackendRouteAuthority("dure-far", "far-1", "far"),
				selectionRevision: 9,
				launchSelection: { model: "other", effort: null, permissionMode: "default" },
			}),
		);
		expect(box.result.current).toMatchObject({
			loaded: true,
			...running.launchSelection,
		});
		expect(mocks.inspect).toHaveBeenCalledOnce();
	});

	it("reads a Chat agent listed after another computer's with the same ID", async () => {
		const executionProfile = { kind: "provider_default" as const };
		const far = agentFixture({
			...agent,
			runtimeBinding: undefined,
			interactionProfile: {
				schemaVersion: 1,
				kind: "structured_protocol",
				interactionSessionId: "interaction-1",
				backendProfileId: "far",
			},
		});
		// The first one's change waits for a repair, which stays its own.
		const parked = { operationId: "operation-1" } as never;
		useStore.setState({
			agents: [agent, far],
			agentRuntimeRepair: { [agent.id]: parked },
		});
		mocks.inspect.mockResolvedValue({
			...running,
			backendProfileId: "far",
			routeAuthority: testDureBackendRouteAuthority("dure-far", "far-1", "far"),
			interactionProfile: "structured_protocol",
			interactionSessionId: "interaction-1",
			binding: {
				schemaVersion: 1,
				interactionSessionId: "interaction-1",
				agentId: agent.id,
				providerId: "codex",
				executionProfile,
				providerConversationRef: "conversation-1",
				runtime: { runtimeGeneration: "runtime-1", providerEpoch: "provider-1" },
				timelineEpoch: "timeline-1",
				bindingRevision: 1,
				historyComplete: true,
				createdAtMs: 1,
				updatedAtMs: 1,
			},
		});
		const box = renderHook(
			() =>
				useAgentLaunchSelectionView(
					useStore((state) => state.agents[1]),
					agent.id,
					{ backendProfileId: "far" },
				).launchSelection,
		);
		await waitFor(() =>
			expect(box.result.current).toMatchObject({
				loaded: true,
				...running.launchSelection,
			}),
		);
		expect(useStore.getState().agents[0]).toEqual(agent);
		expect(useStore.getState().agentRuntimeRepair[agent.id]).toBe(parked);
	});

	it("reports no failure for a runtime that is not running", async () => {
		mocks.inspect.mockResolvedValue({ ...running, state: "unmanaged" });
		const box = renderBox();
		await waitFor(() => expect(mocks.inspect).toHaveBeenCalled());
		await act(async () => {});
		expect(box.result.current).toMatchObject({
			loaded: false,
			hydrationError: false,
		});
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

	it("says a pick restarts when an account-only switch waits on a Chat that otherwise takes in-place picks (#2718)", async () => {
		const waitingChat = agentFixture({
			...structured,
			provider: "codex",
			interactionProfile: {
				...structured.interactionProfile!,
				interactionSessionId: "interaction-waiting-account",
			},
			atRest: {
				changeId: "account-wait-1",
				askedRevision: 2,
				askedAtMs: 1_000,
				deadlineMs: 61_000,
				choice: { account: { id: "acct-2" } },
			},
		});
		useStore.setState({ agents: [waitingChat] });
		mocks.inspect.mockResolvedValue({
			...running,
			atRest: waitingChat.atRest,
			interactionProfile: "structured_protocol",
			interactionSessionId: "interaction-waiting-account",
			binding: {
				schemaVersion: 1,
				interactionSessionId: "interaction-waiting-account",
				agentId: waitingChat.id,
				providerId: "codex",
				executionProfile: { kind: "provider_default" as const },
				providerConversationRef: "conversation-1",
				runtime: { runtimeGeneration: "runtime-1", providerEpoch: "provider-1" },
				timelineEpoch: "timeline-1",
				bindingRevision: 1,
				historyComplete: true,
				createdAtMs: 1,
				updatedAtMs: 1,
			},
		});
		function Surface({ turnRunning = false }: { turnRunning?: boolean }) {
			const launch = useView({ backendProfileId: "local" });
			return (
				<AgentLaunchSelectionControls
					runtime="chat"
					provider="codex"
					catalog={codexModelCatalog}
					launch={launch}
					busy={false}
					turnRunning={turnRunning}
					turnSettings={{ model: "gpt-5.6-sol", effort: "high" }}
				/>
			);
		}
		const view = render(<Surface />);
		await waitFor(() =>
			expect(
				screen.getByRole("combobox", { name: t("agents.chat.modelLabel") })
					.textContent,
			).toContain("GPT-5.6 Sol"),
		);
		const modelTrigger = screen.getByRole("combobox", {
			name: t("agents.chat.modelLabel"),
		});
		fireEvent.keyDown(modelTrigger, { key: "ArrowDown" });
		const listbox = screen.getByRole("listbox");
		expect(
			[...listbox.querySelectorAll("p")].map((row) => row.textContent),
		).toEqual([t("agents.runtime.pickRestarts")]);
		fireEvent.keyDown(listbox, { key: "Escape" });

		// During a turn, the pills lock just as they do for a pending settings switch.
		view.rerender(<Surface turnRunning />);
		expect(
			screen
				.getByRole("combobox", { name: t("agents.chat.modelLabel") })
				.hasAttribute("disabled"),
		).toBe(true);

		// Once the account switch ended with a cause, a new pick replaces it
		// and takes effect in place again.
		act(() => {
			useStore.setState({
				agents: [
					{
						...waitingChat,
						atRest: {
							changeId: "account-wait-1",
							askedRevision: 2,
							askedAtMs: 1_000,
							deadlineMs: 61_000,
							choice: { account: { id: "acct-2" } },
							cause: "at_rest_deadline_exceeded",
						},
					},
				],
			});
		});
		view.rerender(<Surface />);
		fireEvent.keyDown(
			screen.getByRole("combobox", { name: t("agents.chat.modelLabel") }),
			{ key: "ArrowDown" },
		);
		expect(
			[...screen.getByRole("listbox").querySelectorAll("p")].map(
				(row) => row.textContent,
			),
		).toEqual([t("agents.runtime.pickAppliesNextTurn")]);
	});
});
