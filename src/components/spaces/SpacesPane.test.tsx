// @vitest-environment jsdom
import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
	within,
} from "@testing-library/react";
import { Profiler } from "react";
import { createDockview } from "dockview-react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ProviderConversationRecord } from "@/lib/agents/providerConversationDiscovery";
import { endSpacesRowDrag } from "@/lib/spaces/spacesDrag";
import type { Agent, Project } from "@/types";
import { open as openDialog } from "@tauri-apps/plugin-dialog";

import { prepareAgentRemoval, executeAgentRemoval } from "@/lib/agents/resourceLifecycle";
import { registerDockview, unregisterDockview } from "@/lib/workspace/dock/dockRegistry";
import { agentRemovalRegistrationIdentity } from "@/lib/agents/agentRemovalRegistration";
vi.mock("@/lib/agents/resourceLifecycle", async (importOriginal) => ({
  ...await importOriginal<typeof import("@/lib/agents/resourceLifecycle")>(),
  prepareAgentRemoval: vi.fn(),
  executeAgentRemoval: vi.fn(),
}));

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/window", () => ({
	getCurrentWindow: () => ({ label: "main" }),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({
	ask: vi.fn(),
	confirm: vi.fn(),
	message: vi.fn(),
	open: vi.fn(),
}));
vi.mock("@/lib/workspace/dock/openScmPanel", () => ({
	openGitPanel: vi.fn(),
	openDiffPanel: vi.fn(),
	openSessionDiffPanel: vi.fn(),
}));
vi.mock("@/lib/workspace/dock", async (importOriginal) => {
	const original = await importOriginal<typeof import("@/lib/workspace/dock")>();
	const { getDragState, setDragState } = await import(
		"@/lib/workspace/pane/paneDragState"
	);
	const movePanelsToDesktop = vi.fn();
	return {
		...original,
		movePanelsToDesktop,
		// Mirrors the real helper: the pane-tab drag is spent, then moved.
		movePanelToDesktop: vi.fn((targetDesktopId: string) => {
			const drag = getDragState();
			setDragState(null);
			if (!drag || drag.fromDesktopId === targetDesktopId) return;
			void movePanelsToDesktop([drag], targetDesktopId);
		}),
		openAgentPanel: vi.fn(),
		openAgentPanelOnDesktop: vi.fn(),
		withDesktopDockview: vi.fn(),
	};
});
vi.mock("@/lib/workspace/dock/panelFocusHandoff", () => ({
	navigateToPanel: vi.fn(),
}));
vi.mock("@/lib/workspace/pane/paneCloseCoordinator", () => ({
	closePanelById: vi.fn(),
}));
vi.mock("@/lib/workspace/window/windows", () => ({
	openAgentDiffWindow: vi.fn(),
}));
vi.mock("@/lib/agents/agentRemovalDialog", () => ({
	openAgentRemovalDialog: vi.fn(),
}));
vi.mock("@/lib/agents/agentInstalls", () => ({
	useAvailableProviders: () => ["claude", "codex"],
	useQuickStartProviders: (limit: number) => ({
		available: ["claude", "codex"],
		quick: ["claude", "codex"].slice(0, limit),
	}),
}));

const providerConversationMocks = vi.hoisted(() => ({
	list: vi.fn<() => Promise<ProviderConversationRecord[]>>(async () => []),
}));

vi.mock("@/lib/agents/providerConversationDiscovery", () => ({
	listProviderConversations: providerConversationMocks.list,
}));
vi.mock("@/lib/spaces/unopenedAgentPresentation", async (importOriginal) => {
	const original =
		await importOriginal<
			typeof import("@/lib/spaces/unopenedAgentPresentation")
		>();
	return {
		...original,
		unopenedAgentConversation: vi.fn(original.unopenedAgentConversation),
	};
});

import { activityLabel } from "@/components/agents/StatusBits";
import { SpacesPane } from "@/components/spaces/SpacesPane";
import { publishConversationMetadata } from "@/lib/agents/chat/conversationPresentationState";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { t } from "@/lib/i18n";
import { resetRecentSessionHistoryForTests } from "@/lib/sessions/recentSessionHistoryResource";
import { useSpacesCollapsedGroups } from "@/lib/spaces/spacesCollapsedGroupsStore";
import { useSpacesPaneUi } from "@/lib/spaces/spacesPaneUiStore";
import { unopenedAgentConversation } from "@/lib/spaces/unopenedAgentPresentation";
import {
	movePanelsToDesktop,
	openAgentPanelOnDesktop,
	withDesktopDockview,
} from "@/lib/workspace/dock";
import { navigateToPanel } from "@/lib/workspace/dock/panelFocusHandoff";
import { useUnopenedAgentVisibilityStore } from "@/lib/spaces/unopenedAgentVisibilityStore";
import { useHiddenPanes } from "@/lib/workspace/pane/hiddenPanesStore";
import { useHiddenFilePanes } from "@/lib/workspace/pane/hiddenFilePanesStore";
import {
	getDragState,
	setDragState,
} from "@/lib/workspace/pane/paneDragState";
import { useStore } from "@/store";
import { agentPinKey } from "@/lib/agents/agentPin";
import { buttonDisabled } from "@/qa/buttonDisabled";

const conversationLookupCalls = () =>
	vi.mocked(unopenedAgentConversation).mock.calls.length;

const PROJECTS: Project[] = [
	{
		id: "p1",
		name: "Repo One",
		path: "/repo-one",
		kind: "local",
		isRepo: true,
	},
	{
		id: "p2",
		name: "Repo Two",
		path: "/repo-two",
		kind: "local",
		isRepo: true,
	},
];

/** The pane title authority shows the name the user chose (`displayName`);
 *  a bare registry name falls back to the worktree folder. */
function makeAgent(id: string, projectId: string, name: string): Agent {
	return {
		id,
		name: id,
		displayName: name,
		provider: "claude",
		projectId,
		worktreePath: `${projectId === "p1" ? "/repo-one" : "/repo-two"}/wt-${id}`,
		branch: `agent/${id}`,
		sessionId: `session-${id}`,
		sessionKind: "pty",
	};
}

const DESKTOPS = [
	{ id: "desk-1", name: "One" },
	{ id: "desk-2", name: "Two" },
	{ id: "desk-3", name: "Three" },
];

function agentPane(agentId: string) {
	return { contentComponent: "agent", params: { agentRef: { agentId } } };
}

function seedStore() {
	useStore.setState({
		spaces: DESKTOPS,
		desktops: DESKTOPS,
		activeSpaceId: "desk-1",
		activeDesktopId: "desk-1",
		projects: PROJECTS,
		pinnedPanes: {},
		pinnedProjects: [],
		agents: [
			makeAgent("agent-a", "p1", "Alpha Open"),
			makeAgent("agent-b", "p2", "Bravo Open"),
			makeAgent("agent-u1", "p1", "U Alpha"),
			makeAgent("agent-u2", "p1", "U Bravo"),
			makeAgent("agent-u3", "p2", "U Charlie"),
		],
		layouts: {
			"desk-1": { panels: { "agent:agent-a": agentPane("agent-a") } },
			"desk-2": { panels: { "agent:agent-b": agentPane("agent-b") } },
		},
	});
}

function dragDataTransfer() {
	const values = new Map<string, string>();
	return {
		effectAllowed: "none",
		dropEffect: "none",
		getData: vi.fn((type: string) => values.get(type) ?? ""),
		setData: vi.fn((type: string, value: string) => values.set(type, value)),
		setDragImage: vi.fn(),
	} as unknown as DataTransfer;
}

const REPO_ONE_KEY = '["project","p1"]';

// The fold store starts with the unopened queue folded; these tests reason
// about a fully open list unless they say otherwise.
beforeEach(() => {
	useSpacesCollapsedGroups.setState({ collapsed: {} });
});

afterEach(() => {
	cleanup();
	endSpacesRowDrag();
	resetRecentSessionHistoryForTests();
	useStore.setState({
		layouts: {},
		projects: [],
		pinnedPanes: {},
		agents: [],
	});
	useAgentAttention.setState({
		episodes: {},
		turns: {},
		readMarks: {},
		watchedFinishes: {},
		displayStates: {},
	});
	useSpacesPaneUi.setState({ query: "" });
	useSpacesCollapsedGroups.setState({ collapsed: {} });
	useHiddenFilePanes.setState({ hidden: {} });
	useHiddenPanes.setState({ hidden: {} });
	useUnopenedAgentVisibilityStore.setState({ hidden: [] });
	useStore.setState({ agentActivity: {} });
	useStore.setState({ focusCtx: null });
	setDragState(null);
	vi.clearAllMocks();
	vi.mocked(invoke).mockReset();
	providerConversationMocks.list.mockResolvedValue([]);
});

describe("SpacesPane hierarchy", () => {
	it("does not commit the complete pane for geometry-only layout writes", async () => {
		seedStore();
		const onRender = vi.fn();
		render(
			<Profiler id="spaces" onRender={onRender}>
				<SpacesPane />
			</Profiler>,
		);
		await act(async () => {
			await Promise.resolve();
		});
		const before = onRender.mock.calls.length;
		for (let index = 0; index < 32; index += 1) {
			act(() =>
				useStore.getState().saveLayout("desk-1", {
					grid: { width: 1200 + index, height: 800 },
					panels: { "agent:agent-a": agentPane("agent-a") },
				}),
			);
		}
		expect(screen.getByText("Alpha Open")).toBeTruthy();
		expect(screen.getByText("U Alpha")).toBeTruthy();
		expect(onRender.mock.calls.length - before).toBe(0);
		act(() =>
			useStore.setState((state) => ({
				agents: state.agents.map((agent) =>
					agent.id === "agent-a"
						? { ...agent, displayName: "Updated Alpha" }
						: agent,
				),
			})),
		);
		expect(screen.getByText("Updated Alpha")).toBeTruthy();
		expect(onRender.mock.calls.length).toBeGreaterThan(before);
	});

	it("recovers a persisted empty search into a direct folder picker without a management dialog", async () => {
		seedStore();
		vi.mocked(openDialog).mockResolvedValueOnce(null);
		useStore.setState({ projects: [], agents: [], layouts: {} });
		useSpacesPaneUi.setState({ query: "old search" });
		render(<SpacesPane />);

		const search = screen.getByRole("searchbox", {
			name: t("spaces.pane.searchPlaceholder"),
		});
		expect((search as HTMLInputElement).value).toBe("old search");
		expect(
			screen.queryByRole("button", { name: t("spaces.empty.addFolder") }),
		).toBeNull();
		fireEvent.click(screen.getByRole("button", { name: t("common.clearSearch") }));
		expect((search as HTMLInputElement).value).toBe("");
		fireEvent.click(
			screen.getByRole("button", { name: t("spaces.empty.addFolder") }),
		);
		await waitFor(() => expect(openDialog).toHaveBeenCalledWith({
			directory: true,
			multiple: false,
			title: t("common.chooseWorkingFolder"),
		}));
		expect(screen.queryByRole("dialog")).toBeNull();
		expect(useStore.getState().projects).toEqual([]);
		expect(screen.getByRole("button", { name: t("spaces.empty.addFolder") })).toBeTruthy();
	});

	it("uses the exact provider thread title and activity time for an unopened agent", async () => {
		const now = Date.now();
		seedStore();
		useStore.setState((state) => ({
			agents: state.agents.map((agent) =>
				agent.id === "agent-u1"
					? {
						...agent,
						displayName: undefined,
						conversationId: "conversation-u1",
					}
					: agent,
			),
		}));
		providerConversationMocks.list.mockResolvedValue([
			{
				provider: "claude",
				id: "conversation-u1",
				cwd: "/repo-one/wt-agent-u1",
				title: "Review the reconnect lifecycle",
				mtime: now / 1000,
				resumeCapability: "exact",
				executionLocation: "local",
			},
		]);

		render(<SpacesPane />);

		expect(
			await screen.findByText("Review the reconnect lifecycle"),
		).toBeTruthy();
		expect(screen.queryByText("2시간 전")).toBeNull();
		act(() => publishConversationMetadata("agent-u1", "conversation-u1", {
			title: "Review the reconnect lifecycle",
			activityAt: new Date(now - 2 * 60 * 60 * 1_000).toISOString(),
		}));
		expect(screen.getByText("2시간 전")).toBeTruthy();
	});

	it("comes back where it was scrolled when the tab returns, as the Files tree does", () => {
		seedStore();
		const first = render(<SpacesPane />);
		const viewport = first.container.querySelector(
			'[data-slot="scroll-area-viewport"]',
		) as HTMLElement;
		viewport.scrollTop = 120;
		fireEvent.scroll(viewport);
		first.unmount();

		const second = render(<SpacesPane />);
		const restored = second.container.querySelector(
			'[data-slot="scroll-area-viewport"]',
		) as HTMLElement;
		expect(restored.scrollTop).toBe(120);
	});

	it("does not show an empty result beside a pinned search match", () => {
		seedStore();
		useStore.setState({ pinnedPanes: { [agentPinKey("local", "agent-b")]: true } });

		render(<SpacesPane />);

		act(() => {
			useSpacesPaneUi.getState().setQuery("Bravo Open");
		});

		expect(screen.getByText("Bravo Open")).toBeTruthy();
		expect(screen.queryByRole("status")).toBeNull();
		act(() => useSpacesPaneUi.getState().setQuery("Alpha"));
		expect(screen.queryByText("Bravo Open")).toBeNull();
		expect(document.querySelector("[data-spaces-pinned]")).toBeNull();
	});

});

describe("SpacesPane derivation cost", () => {
	it("ignores activity and attention publications outside every displayed agent", async () => {
		seedStore();
		const onRender = vi.fn();
		render(
			<Profiler id="spaces" onRender={onRender}>
				<SpacesPane />
			</Profiler>,
		);
		await act(async () => {
			await Promise.resolve();
		});
		const commits = onRender.mock.calls.length;
		const lookups = conversationLookupCalls();
		for (let index = 0; index < 32; index += 1) {
			act(() =>
				useStore
					.getState()
					.setAgentActivity(
						"not-registered",
						index % 2 ? "working" : "waiting",
					),
			);
			act(() =>
				useAgentAttention.getState().applyAttentionResolution({
					displayStates: {
						...useAgentAttention.getState().displayStates,
						"not-registered": index % 2 ? "blocked" : "waiting",
					},
					bumps: [{ agentId: "not-registered", kind: "approval" }],
					consumedArms: [],
				}),
			);
			act(() => useAgentAttention.getState().ack("not-registered"));
		}
		expect.soft(onRender.mock.calls.length - commits).toBe(0);
		expect(conversationLookupCalls() - lookups).toBe(0);
		expect(screen.getByText("U Alpha")).toBeTruthy();
		expect(screen.getByText("Alpha Open")).toBeTruthy();
	});

	it("keeps unopened activity, unread ordering, acknowledgement and hidden episode recovery current", () => {
		seedStore();
		const { container } = render(<SpacesPane />);
		const ids = () =>
			[...container.querySelectorAll('[data-space-kind="unopened-agent"]')].map(
				(row) => row.getAttribute("data-agent-id"),
			);
		const row = () =>
			container.querySelector('[data-agent-id="agent-u2"]') as HTMLElement;
		act(() => useStore.getState().setAgentActivity("agent-u2", "connecting"));
		expect(
			within(row()).getByRole("img", { name: activityLabel("connecting") }),
		).toBeTruthy();
		// agent-u2 finishes its turn `completed` in front of this window while
		// agent-u1 works: a result nobody has read asks for the person first.
		const bump = (completed: number) =>
			useAgentAttention.getState().applyAttentionResolution({
				displayStates: { "agent-u1": "working", "agent-u2": "waiting" },
				bumps: [{ agentId: "agent-u2", kind: "done" }],
				consumedArms: [],
				turns: { "agent-u2": { terminalEpoch: "terminal-1", completed } },
			});
		act(() => bump(1));
		expect(ids().slice(0, 2)).toEqual(["agent-u2", "agent-u1"]);
		const working = container.querySelector(
			'[data-agent-id="agent-u1"]',
		) as HTMLElement;
		expect(
			within(working).getByRole("img", { name: activityLabel("working") }),
		).toBeTruthy();
		act(() => useAgentAttention.getState().ack("agent-u2"));
		expect(ids().slice(0, 2)).toEqual(["agent-u1", "agent-u2"]);
		act(() =>
			useUnopenedAgentVisibilityStore
				.getState()
				.hide({ id: "agent-u2", episode: 1 }),
		);
		expect(row()).toBeNull();
		act(() => useAgentAttention.getState().ack("agent-u2"));
		expect(row()).toBeNull();
		act(() => bump(2));
		expect(ids().slice(0, 2)).toEqual(["agent-u2", "agent-u1"]);
		act(() =>
			useAgentAttention.setState({
				displayStates: {},
				episodes: {},
				turns: {},
				readMarks: {},
				watchedFinishes: {},
			}),
		);
		act(() => useUnopenedAgentVisibilityStore.getState().restoreAll());
		expect(
			within(row()).getByRole("img", { name: activityLabel("connecting") }),
		).toBeTruthy();
	});

	it("resubscribes when unopened candidates are added, opened, hidden, restored or removed", async () => {
		seedStore();
		const onRender = vi.fn();
		const { container } = render(
			<Profiler id="spaces" onRender={onRender}>
				<SpacesPane />
			</Profiler>,
		);
		await act(async () => {
			await Promise.resolve();
		});
		const row = () =>
			container.querySelector(
				'[data-space-kind="unopened-agent"][data-agent-id="agent-new"]',
			);
		act(() => useStore.getState().setAgentActivity("agent-new", "connecting"));
		act(() =>
			useStore.setState((state) => ({
				agents: [...state.agents, makeAgent("agent-new", "p1", "New Agent")],
			})),
		);
		expect(
			within(row() as HTMLElement).getByRole("img", {
				name: activityLabel("connecting"),
			}),
		).toBeTruthy();
		act(() =>
			useStore.setState((state) => ({
				layouts: {
					...state.layouts,
					"desk-3": { panels: { "agent:agent-new": agentPane("agent-new") } },
				},
			})),
		);
		expect(row()).toBeNull();
		act(() => useStore.getState().setAgentActivity("agent-new", "exited"));
		act(() =>
			useStore.setState((state) => ({
				layouts: { ...state.layouts, "desk-3": { panels: {} } },
			})),
		);
		expect(
			within(row() as HTMLElement).getByRole("img", {
				name: activityLabel("exited"),
			}),
		).toBeTruthy();
		act(() => useHiddenPanes.getState().markHidden("agent-new", "desk-3", "agent:agent-new"));
		expect(row()).toBeNull();
		act(() => useStore.getState().setAgentActivity("agent-new", "connecting"));
		act(() => useHiddenPanes.getState().clearHidden("agent-new"));
		expect(
			within(row() as HTMLElement).getByRole("img", {
				name: activityLabel("connecting"),
			}),
		).toBeTruthy();
		act(() =>
			useStore.setState((state) => ({
				agents: state.agents.filter((agent) => agent.id !== "agent-new"),
			})),
		);
		expect(row()).toBeNull();
		const commits = onRender.mock.calls.length;
		const lookups = conversationLookupCalls();
		act(() => useStore.getState().setAgentActivity("agent-new", "exited"));
		act(() =>
			useAgentAttention
				.getState()
				.applyAttentionResolution({
					displayStates: { "agent-new": "blocked" },
					bumps: [],
					consumedArms: [],
				}),
		);
		expect.soft(onRender.mock.calls.length - commits).toBe(0);
		expect(conversationLookupCalls() - lookups).toBe(0);
	});

	it("looks up provider history only for unopened rows after an agent edit", () => {
		seedStore();
		render(<SpacesPane />);
		const baseline = conversationLookupCalls();

		act(() => {
			useStore.setState((state) => ({
				agents: state.agents.map((agent) =>
					agent.id === "agent-a"
						? { ...agent, displayName: "Renamed Open" }
						: agent,
				),
			}));
		});

		expect(screen.getByText("Renamed Open")).toBeTruthy();
		expect(conversationLookupCalls() - baseline).toBe(3);
	});

	it("derives the unopened list with one conversation lookup per attention event", () => {
		seedStore();
		render(<SpacesPane />);
		const baseline = conversationLookupCalls();

		act(() => {
			useAgentAttention.setState((state) => ({
				readMarks: { ...state.readMarks, "agent-u1": { "terminal-1": 0 } },
			}));
		});

		// The provider inventory is indexed once, then each unopened candidate
		// performs one O(1) exact-identity lookup before sorting.
		expect(conversationLookupCalls() - baseline).toBe(3);
	});
});

describe("SpacesPane selection", () => {
	/** A third repository after Repo Two, so a range can span a fold. */
	function seedThirdRepository() {
		useStore.setState((state) => ({
			projects: [
				...state.projects,
				{
					id: "p3",
					name: "Repo Three",
					path: "/repo-three",
					kind: "local",
					isRepo: true,
				},
			],
			agents: [
				...state.agents,
				{
					...makeAgent("agent-c", "p3", "Charlie Open"),
					worktreePath: "/repo-three/wt-agent-c",
				},
			],
			layouts: {
				...state.layouts,
				"desk-2": {
					panels: {
						"agent:agent-b": agentPane("agent-b"),
						"agent:agent-c": agentPane("agent-c"),
					},
				},
			},
		}));
	}
	/** The row's main button — the click target that selects and navigates. */
	const row = (container: HTMLElement, key: string) => {
		const node = container.querySelector<HTMLElement>(
			`[data-space-key="${key}"] button`,
		);
		if (!node) throw new Error(`row ${key} did not render`);
		return node;
	};
	const selectedKeys = (container: HTMLElement) =>
		[...container.querySelectorAll("[data-space-selected]")].map((node) =>
			node.getAttribute("data-space-key"),
		);

	it("ranges across Spaces and drops panes hidden by a Space fold or search", () => {
		seedStore();
		seedThirdRepository();
		const { container } = render(<SpacesPane />);
		fireEvent.click(row(container, "agent:agent-a"), { ctrlKey: true });
		fireEvent.click(row(container, "agent:agent-c"), { shiftKey: true });
		expect(selectedKeys(container)).toEqual(["agent:agent-a", "agent:agent-b", "agent:agent-c"]);
		fireEvent.click(screen.getByText("One"));
		expect(selectedKeys(container)).toEqual(["agent:agent-b", "agent:agent-c"]);
		fireEvent.change(screen.getByRole("searchbox"), { target: { value: "Bravo" } });
		expect(selectedKeys(container)).toEqual(["agent:agent-b"]);
	});
});

describe("SpacesPane unopened agents by repository", () => {
	const unopenedRegion = (name: string) =>
		screen.getByRole("region", {
			name: `${t("spaces.pane.unopenedAgents")} ${name}`,
		});

  it("clears all unopened agents including hidden/search-filtered rows, preserves worktrees, and prevents duplicate dispatch", async () => {
    seedStore();
    useUnopenedAgentVisibilityStore.getState().hide({ id: "agent-u2", episode: 0 });
    useSpacesPaneUi.setState({ query: "U Alpha" });
    let finish!: () => void;
    const pending = new Promise<void>((resolve) => { finish = resolve; });
    vi.mocked(prepareAgentRemoval).mockImplementation(async (id) => ({
      preview: { agents: [useStore.getState().agents.find((agent) => agent.id === id)!] },
    }));
    vi.mocked(executeAgentRemoval).mockImplementation(async () => {
      await pending;
      return { agentIds: [] };
    });
    render(<SpacesPane />);
    const clear = screen.getByRole("button", { name: t("spaces.pane.clearUnopened") });
    fireEvent.click(clear);
    fireEvent.click(clear);
    await waitFor(() => expect(executeAgentRemoval).toHaveBeenCalledTimes(3));
    expect(vi.mocked(prepareAgentRemoval).mock.calls).toEqual(
      useStore.getState().agents.filter((agent) => agent.id.startsWith("agent-u")).map((agent) => [
        agent.id, { deleteWorktree: false, expectedIdentity: agentRemovalRegistrationIdentity(agent) },
      ]),
    );
    expect(clear.getAttribute("aria-disabled")).toBe("true");
    await act(async () => finish());
    expect(buttonDisabled(clear)).toBe(false);
  });

  it("skips an agent whose pane opens while removal is being prepared", async () => {
    seedStore();
    const element = document.createElement("div");
    document.body.append(element);
    const api = createDockview(element, {
      createComponent: () => ({ element: document.createElement("div"), init() {} }),
    });
    vi.mocked(prepareAgentRemoval).mockImplementation(async (id) => {
      if (id === "agent-u1") {
        api.addPanel({ id: "new-slot", component: "agent", params: { agentRef: { agentId: id } } });
        registerDockview("clear-test", api);
      }
      return { preview: { agents: [useStore.getState().agents.find((agent) => agent.id === id)!] } };
    });
    vi.mocked(executeAgentRemoval).mockResolvedValue({ agentIds: [] });
    try {
      render(<SpacesPane />);
      fireEvent.click(screen.getByRole("button", { name: t("spaces.pane.clearUnopened") }));
      await waitFor(() => expect(executeAgentRemoval).toHaveBeenCalledTimes(2));
      expect(vi.mocked(executeAgentRemoval).mock.calls.map(([operation]) => operation.preview.agents[0].id))
        .toEqual(["agent-u2", "agent-u3"]);
    } finally {
      unregisterDockview("clear-test", api);
      api.dispose();
      element.remove();
    }
  });

  it("reports a failed removal and still clears the other unopened agents", async () => {
    seedStore();
    vi.mocked(prepareAgentRemoval).mockImplementation(async (id) => {
      if (id === "agent-u2") throw new Error("Host unreachable");
      return { preview: { agents: [useStore.getState().agents.find((agent) => agent.id === id)!] } };
    });
    vi.mocked(executeAgentRemoval).mockImplementation(async (operation) => {
      const ids = operation.preview.agents.map((agent) => agent.id);
      useStore.setState((state) => ({ agents: state.agents.filter((agent) => !ids.includes(agent.id)) }));
      return { agentIds: ids };
    });
    render(<SpacesPane />);
    fireEvent.click(screen.getByRole("button", { name: t("spaces.pane.clearUnopened") }));
    await waitFor(() => expect(screen.getByRole("alert").textContent).toContain("U Bravo: Host unreachable"));
    expect(useStore.getState().agents.map((agent) => agent.id)).toEqual(["agent-a", "agent-b", "agent-u2"]);
    expect(executeAgentRemoval).toHaveBeenCalledTimes(2);
  });

	it("groups the unopened agents under their repositories and folds a group on its own", () => {
		seedStore();
		render(<SpacesPane />);

		const repoOne = unopenedRegion("Repo One");
		expect(within(repoOne).getByText("U Alpha")).toBeTruthy();
		expect(within(repoOne).getByText("U Bravo")).toBeTruthy();
		expect(within(unopenedRegion("Repo Two")).getByText("U Charlie")).toBeTruthy();
		// The queue only names the repository: no quick-add rail on its head row
		expect(
			within(repoOne).queryByRole("button", { name: t("common.openTerminal") }),
		).toBeNull();
		expect(screen.queryByRole("region", { name: "Repo One" })).toBeNull();
		fireEvent.click(within(repoOne).getByRole("button", { name: "Repo One" }));

		expect(within(repoOne).queryByText("U Alpha")).toBeNull();
		// The Space has an independent fold.
		expect(screen.getByText("Alpha Open")).toBeTruthy();
		expect(useSpacesCollapsedGroups.getState().collapsed).toEqual({
			[`unopened ${REPO_ONE_KEY}`]: true,
		});
	});

	it("starts folded — the queue is closed until someone opens it", () => {
		seedStore();
		// The store's own initial state, not the test reset's open map.
		useSpacesCollapsedGroups.setState(useSpacesCollapsedGroups.getInitialState());
		render(<SpacesPane />);
		const section = screen.getByRole("region", {
			name: t("spaces.pane.unopenedAgents"),
		});

		expect(
			within(section)
				.getByRole("button", { name: new RegExp(t("spaces.pane.unopenedAgents")) })
				.getAttribute("aria-expanded"),
		).toBe("false");
		expect(within(section).queryByText("U Alpha")).toBeNull();
		// The open list is not folded by default.
		expect(screen.getByText("Alpha Open")).toBeTruthy();
	});

	it("folds the whole section from its heading and remembers it", () => {
		seedStore();
		render(<SpacesPane />);
		const section = screen.getByRole("region", {
			name: t("spaces.pane.unopenedAgents"),
		});
		const toggle = within(section).getByRole("button", {
			name: new RegExp(t("spaces.pane.unopenedAgents")),
		});
		expect(toggle.getAttribute("aria-expanded")).toBe("true");
		// The label leads, in the column the other headings use; the chevron
		// trails at the far end of the row.
		expect(toggle.firstElementChild?.tagName).toBe("H3");
		expect(toggle.lastElementChild?.tagName.toLowerCase()).toBe("svg");

		fireEvent.click(toggle);

		expect(within(section).queryByText("U Alpha")).toBeNull();
		expect(within(section).queryByText("U Charlie")).toBeNull();
		expect(toggle.getAttribute("aria-expanded")).toBe("false");
		expect(useSpacesCollapsedGroups.getState().collapsed).toEqual({ unopened: true });
		// The open list is untouched.
		expect(screen.getByText("Alpha Open")).toBeTruthy();
	});
});

describe("SpacesPane pane movement", () => {
	it.each(["same desktop", "malformed payload", "empty payload"])(
		"does not move a row with %s",
		(reason) => {
			seedStore();
			const { container } = render(<SpacesPane />);
			const source = container.querySelector('[data-space-key="agent:agent-a"]');
			const target = container.querySelector(
				`[data-desktop-id="${reason === "same desktop" ? "desk-1" : "desk-2"}"]`,
			);
			if (!source || !target) throw new Error("pane drag fixture did not render");
			const dataTransfer = dragDataTransfer();
			fireEvent.dragStart(source, { dataTransfer });
			if (reason !== "same desktop") {
				dataTransfer.setData("text/plain", reason === "empty payload" ? "" : "dure:{");
			}
			fireEvent.drop(target, { dataTransfer });
			expect(movePanelsToDesktop).not.toHaveBeenCalled();
			expect(getDragState()).toBeNull();
		},
	);

	it("moves the payload once after window capture has cleared the drag identity", () => {
		seedStore();
		const { container } = render(<SpacesPane />);
		const source = container.querySelector('[data-space-key="agent:agent-a"]');
		const target = container.querySelector('[data-desktop-id="desk-2"]');
		if (!source || !target) throw new Error("pane drag fixture did not render");
		const dataTransfer = dragDataTransfer();
		window.addEventListener("drop", endSpacesRowDrag, true);
		try {
			fireEvent.dragStart(source, { dataTransfer });
			fireEvent.dragOver(target, { dataTransfer });
			fireEvent.drop(target, { dataTransfer });

			expect(movePanelsToDesktop).toHaveBeenCalledOnce();
			expect(movePanelsToDesktop).toHaveBeenCalledWith(
				[{ panelId: "agent:agent-a", fromDesktopId: "desk-1" }],
				"desk-2",
			);
			expect(getDragState()).toBeNull();
		} finally {
			window.removeEventListener("drop", endSpacesRowDrag, true);
			endSpacesRowDrag();
		}
	});

	it("moves a dragged pane tab once when it is dropped on a space heading", () => {
		seedStore();
		const { container } = render(<SpacesPane />);
		const target = container.querySelector('[data-desktop-id="desk-2"]');
		if (!target) throw new Error("space heading did not render");
		setDragState({ panelId: "agent:agent-a", fromDesktopId: "desk-1" });
		const dataTransfer = dragDataTransfer();

		fireEvent.dragOver(target, { dataTransfer });
		fireEvent.drop(target, { dataTransfer });

		// The heading sits inside its section; one drop is one move.
		expect(movePanelsToDesktop).toHaveBeenCalledOnce();
		expect(movePanelsToDesktop).toHaveBeenCalledWith(
			[{ panelId: "agent:agent-a", fromDesktopId: "desk-1" }],
			"desk-2",
		);
		// The drag is spent — the next native drag over a section is not a move.
		expect(getDragState()).toBeNull();
	});

	it("moves a dragged pane row to the space whose heading it is dropped on", () => {
		seedStore();
		const { container } = render(<SpacesPane />);
		const source = container.querySelector('[data-space-key="agent:agent-a"]');
		const target = container.querySelector('[data-desktop-id="desk-2"]');
		if (!source || !target) throw new Error("pane drag fixture did not render");
		const dataTransfer = dragDataTransfer();

		fireEvent.dragStart(source, { dataTransfer });
		fireEvent.dragOver(target, { dataTransfer });
		// Only the hovered Space lights up.
		const highlighted = [
			...container.querySelectorAll("[data-space-desktop-section]"),
		].filter((node) => node.className.includes("bg-accent/40"));
		expect(highlighted.map((node) => node.getAttribute("data-space-desktop-section"))).toEqual([
			"desk-2",
		]);
		fireEvent.drop(target, { dataTransfer });

		expect(movePanelsToDesktop).toHaveBeenCalledOnce();
		expect(movePanelsToDesktop).toHaveBeenCalledWith(
			[{ panelId: "agent:agent-a", fromDesktopId: "desk-1" }],
			"desk-2",
		);
	});
});

describe("SpacesPane row of a hidden agent pane", () => {
	it("reopens the pane on its Space, which need not be the one this window shows", () => {
		seedStore();
		act(() =>
			useHiddenPanes.getState().markHidden("agent-b", "desk-2", "agent:agent-b"),
		);
		render(<SpacesPane />);

		fireEvent.click(screen.getByText("Bravo Open"));

		expect(openAgentPanelOnDesktop).toHaveBeenCalledExactlyOnceWith(
			"desk-2",
			expect.objectContaining({ id: "agent-b" }),
		);
		expect(navigateToPanel).not.toHaveBeenCalled();
	});

	it("goes to a pane that is shown, as any row does", () => {
		seedStore();
		render(<SpacesPane />);

		fireEvent.click(screen.getByText("Bravo Open"));

		expect(navigateToPanel).toHaveBeenCalledExactlyOnceWith("desk-2", "agent:agent-b");
		expect(openAgentPanelOnDesktop).not.toHaveBeenCalled();
	});
});

describe("SpacesPane add menu of a Space", () => {
	it("opens a terminal on the Space whose heading was used", async () => {
		seedStore();

		render(<SpacesPane />);

		fireEvent.pointerDown(
			screen.getByRole("button", { name: t("spaces.desktop.addTo", { name: "Two" }) }),
			{ button: 0, ctrlKey: false },
		);
		fireEvent.click(
			await screen.findByRole("menuitem", { name: t("common.openTerminal") }),
		);

		expect(withDesktopDockview).toHaveBeenCalledExactlyOnceWith(
			"desk-2",
			expect.any(Function),
			{ kind: "open-terminal", terminal: { kind: "inherited" } },
		);
	});
});

describe("Spaces and their panes", () => {
	it("tracks Dockview focus on tool panes even with a previous terminal folder context", async () => {
		seedStore();
		const api = createDockview(document.createElement("div"), {
			createComponent: () => ({element: document.createElement("div"), init() {}}),
		});
		api.layout(900,500);
		registerDockview("desk-1", api);
		try {
			const first = api.addPanel({ id: "editor", component: "fileviewer", title: "README", params: {path: "/repo-one/README"} });
			api.addPanel({ id: "web", component: "browser", title: "Preview" });
			const {container, unmount} = render(<SpacesPane />);
			const focused = () => container.querySelector("[data-pane-focused]")?.getAttribute("data-space-key");
			await waitFor(() => expect(focused()).toBe("web"));
			act(() => first.api.setActive());
			await waitFor(() => expect(focused()).toBe("editor"));
			unmount();
		} finally {
			unregisterDockview("desk-1",api);
			api.dispose();
		}
	});

	it("orders Spaces with their windows, stable pins and every pane kind in layout order", () => {
		seedStore();
		const tools = ["fileviewer", "git", "github", "githubissue", "diff", "mobileSimulator", "mockup", "tokeninspector", "launcher", "onboarding"];
		const windows = [
			{ id: "orphan", name: "Orphan", kind: "popout" as const, originSpaceId: "gone" },
			...DESKTOPS,
			{ id: "window", name: "Separate", kind: "popout" as const, originSpaceId: "desk-1" },
		];
		const order = ["term:x", "agent:agent-a", "ssh:x", ...tools, "browser:main"];
		useStore.setState({
			spaces: windows, desktops: windows,
			pinnedPanes: { "desk-1:browser:main": true },
			layouts: {
				"desk-1": {
					grid: { root: { type: "branch", data: [{ type: "leaf", data: { id: "g", views: order } }] } },
					panels: {
						"ssh:x": { contentComponent: "ssh", params: { sessionId: "ssh" } },
						...Object.fromEntries(tools.map(component => [component, { contentComponent: component, title: component }])),
						"agent:agent-a": agentPane("agent-a"),
						"term:x": { contentComponent: "terminal", params: { sessionId: "x", cwd: "/work/shell" } },
						"browser:main": { contentComponent: "browser", title: "Docs" },
					},
				},
				window: { panels: { "browser:main": { contentComponent: "browser", title: "Other browser" } } },
			},
		});
		useAgentAttention.setState({ displayStates: { "agent-a": "input" } });
		const { container } = render(<SpacesPane />);
		const sections = [...container.querySelectorAll<HTMLElement>("[data-space-desktop-section]")];
		expect(sections.map(s => s.dataset.spaceDesktopSection)).toEqual(["desk-1", "window", "desk-2", "desk-3", "orphan"]);
		expect([...sections[0].querySelectorAll<HTMLElement>("[data-space-key]")].map(row => row.dataset.spaceKey))
			.toEqual(["browser:main", ...order.slice(0, -1)]);
		expect(within(sections[0]).getByLabelText(t("spaces.group.attentionCount", { n: 1 }))).toBeTruthy();
		expect(sections[2].querySelector("[data-space-key]")).toBeNull();
		fireEvent.click(within(sections[1]).getByText("Other browser"));
		expect(navigateToPanel).toHaveBeenCalledWith("window", "browser:main");
		fireEvent.click(within(sections[1]).getByText("Other browser"), { ctrlKey: true });
		expect(sections[1].querySelector("[data-space-selected]")).toBeTruthy();
		expect(sections[0].querySelector("[data-space-selected]")).toBeNull();
		const dataTransfer = dragDataTransfer();
		fireEvent.dragStart(within(sections[1]).getByText("Other browser"), { dataTransfer });
		fireEvent.drop(sections[2], {dataTransfer});
		expect(movePanelsToDesktop).toHaveBeenCalledWith(
			[{panelId:"browser:main", fromDesktopId:"window"}], "desk-2");

		expect(container.querySelector("[data-slot=lead-workers]")).toBeNull();
	});

	it("keeps a remote terminal distinct from a local project with the same path", () => {
		seedStore();
		useStore.setState({
			layouts: {
				"desk-1": { panels: { remote: {
					contentComponent: "ssh",
					params: { sessionId: "s", hostId: "gone", cwd: "/repo-one", branch: "review" },
				} } },
			},
		});
		const {container} = render(<SpacesPane />);
		const text = container.querySelector('[data-space-key="remote"]')?.textContent;
		expect(text).toContain("/repo-one");
		expect(text).toContain("review");
		expect(text).toContain("gone");
		expect(text).not.toContain("Repo One");
	});

	it("finds a branch and a hidden file by path and restores the Space fold", () => {
		seedStore();
		useHiddenFilePanes.setState({ hidden: { doc: { desktopId: "desk-3", at: 1, file: { path: "/notes/read.md", source: "local" } } } });
		const { container } = render(<SpacesPane />);
		const input = screen.getByRole("searchbox");
		fireEvent.change(input, { target: { value: " AGENT/AGENT-A " } });
		expect(container.querySelectorAll("[data-space-key]")).toHaveLength(1);
		fireEvent.change(input, { target: { value: "/notes" } });
		expect(screen.getByText("read.md").closest("[data-space-desktop-section]")?.getAttribute("data-space-desktop-section")).toBe("desk-3");
		fireEvent.keyDown(input, { key: "Escape" });
		fireEvent.click(screen.getByText("One"));
		expect(screen.queryByText("Alpha Open")).toBeNull();
		expect(useSpacesCollapsedGroups.getState().collapsed["desk-1"]).toBe(true);
	});
});
