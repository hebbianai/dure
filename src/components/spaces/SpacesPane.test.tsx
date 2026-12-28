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
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ProviderConversationRecord } from "@/lib/agents/providerConversationDiscovery";
import { endSpacesRowDrag } from "@/lib/spaces/spacesDrag";
import type { Agent, Project } from "@/types";
import { open as openDialog } from "@tauri-apps/plugin-dialog";

import { registerDockview, unregisterDockview } from "@/lib/workspace/dock/dockRegistry";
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
vi.mock("@/lib/agents/agentInstalls", () => ({
	useAvailableProviders: () => ["claude", "codex"],
}));

const providerConversationMocks = vi.hoisted(() => ({
	list: vi.fn<() => Promise<ProviderConversationRecord[]>>(async () => []),
}));

vi.mock("@/lib/agents/providerConversationDiscovery", () => ({
	listProviderConversations: providerConversationMocks.list,
}));
import { SpacesPane } from "@/components/spaces/SpacesPane";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { t } from "@/lib/i18n";
import { useSpacesCollapsedGroups } from "@/lib/spaces/spacesCollapsedGroupsStore";
import { useSpacesPaneUi } from "@/lib/spaces/spacesPaneUiStore";
import {
	movePanelsToDesktop,
	openAgentPanelOnDesktop,
	withDesktopDockview,
} from "@/lib/workspace/dock";
import { navigateToPanel } from "@/lib/workspace/dock/panelFocusHandoff";
import { useHiddenPanes } from "@/lib/workspace/pane/hiddenPanesStore";
import { useHiddenFilePanes } from "@/lib/workspace/pane/hiddenFilePanesStore";
import {
	getDragState,
	setDragState,
} from "@/lib/workspace/pane/paneDragState";
import { useStore } from "@/store";
import { agentPinKey } from "@/lib/agents/agentPin";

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

afterEach(() => {
	cleanup();
	endSpacesRowDrag();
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
		expect(screen.queryByText("U Alpha")).toBeNull();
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
		expect(providerConversationMocks.list).not.toHaveBeenCalled();
		expect(screen.queryByText("U Alpha")).toBeNull();
		expect(screen.getByText("Alpha Open")).toBeTruthy();
	});

	it("renames a pane without listing provider history", () => {
		seedStore();
		render(<SpacesPane />);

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
		expect(providerConversationMocks.list).not.toHaveBeenCalled();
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
	it("uses the selected SSH pane in a saved Space even when search hides that pane", async () => {
		seedStore();
		const host = { id: "dev", name: "Dev", user: "dev", auth: "auto", host: "dev.test", port: 22 } as const;
		useStore.setState({
			sshHosts: [host],
			layouts: { "desk-2": {
				activeGroup: "g",
				grid: { root: { type: "leaf", data: { id: "g", views: ["other", "shell"], activeView: "shell" } } },
				panels: {
					other: { contentComponent: "terminal", params: { cwd: "/local", sessionId: "other" } },
					shell: { contentComponent: "ssh", params: { hostId: host.id, cwd: "/repo", sessionId: "shell" } },
				},
			} },
		});
		invoke.mockImplementation(async (command) => {
			if (command === "dure_backend_profiles") return { schemaVersion: 1, profiles: [] };
			throw new Error(command);
		});
		render(<SpacesPane />);
		fireEvent.change(screen.getByRole("searchbox"), { target: { value: "/local" } });
		fireEvent.keyDown(screen.getByRole("button", { name: t("spaces.desktop.addTo", { name: "Two" }) }), { key: "Enter" });
		expect(await screen.findByRole("menuitem", { name: t("common.startNewAgent") })).toBeTruthy();
	});

	it.each(["configured", "unreadable"])("does not offer a start for a server with a %s catalog", async (kind) => {
		seedStore();
		const host = { id: "dev", name: "Dev", user: "dev", auth: "auto", host: "dev.test", port: 22 } as const;
		useStore.setState({
			sshHosts: [host],
			layouts: { "desk-2": { panels: { shell: {
				contentComponent: "ssh", params: { hostId: host.id, cwd: "/repo", sessionId: "shell" },
			} } } },
		});
		invoke.mockImplementation(async (command) => {
			if (command !== "dure_backend_profiles") throw new Error("offline");
			if (kind === "unreadable") throw new Error("unreadable");
			return { schemaVersion: 1, profiles: [{
				id: "different-id", kind: "ssh", default: false, protocolSupported: true, missingCapabilities: [],
				target: { source: "ssh", hostId: "different-id", appHostId: host.id,
					remote: { host: host.host, port: host.port, user: host.user } },
			}] };
		});
		render(<SpacesPane />);
		fireEvent.keyDown(screen.getByRole("button", { name: t("spaces.desktop.addTo", { name: "Two" }) }), { key: "Enter" });
		await screen.findByRole("menu");
		expect(invoke).toHaveBeenCalledWith("dure_backend_profiles");
		expect(screen.getAllByRole("menuitem")).toHaveLength(3);
	});

	it("searches panes only, even when an agent without a pane needs attention", () => {
		seedStore();
		useAgentAttention.setState({ displayStates: { "agent-u1": "blocked" } });
		render(<SpacesPane />);
		expect(screen.queryByText("U Alpha")).toBeNull();
		fireEvent.change(screen.getByRole("searchbox"), { target: { value: "U Alpha" } });
		expect(screen.getByText(t("spaces.empty.noMatches"))).toBeTruthy();
	});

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
		const tools = ["fileviewer", "git", "diff", "mobileSimulator", "mockup", "tokeninspector", "launcher", "onboarding"];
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
