// @vitest-environment jsdom

import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { t } from "@/lib/i18n";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import {
	resetWindowBootForTest,
	windowContentPainted,
} from "@/lib/workspace/boot/windowBootState";
import {
	endedFoldKey,
	RESULTS_TODAY_FOLD_KEY,
	workGroupKey,
} from "@/lib/work/workViewList";
import { WORK_VIEW_DEFAULT } from "@/lib/work/workViewState";
import { shellNodeKey } from "@/lib/agents/relations/shellRelationNodes";
import { useWorkViewStore } from "@/lib/work/workViewStore";
import { useStore } from "@/store";
import {
	hmuxSessionMetadataFixture,
	managedAgentFixture,
	managedBindingFixture,
} from "@/test/agentFixtures";
import { PROVIDERS, type Project, type Space } from "@/types";

const navigation = vi.hoisted(() => ({ revealAgent: vi.fn() }));
vi.mock("@/lib/agents/nextUpNavigation", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/agents/nextUpNavigation")>()),
	revealAgent: navigation.revealAgent,
}));

import { WorkMain } from "@/components/work/WorkMain";
import { WorkPane } from "@/components/work/WorkPane";

// app: coordinator ── worker ── helper (an SSH agent, no pane anywhere)
// api: solo
function agent(
	id: string,
	projectId: string,
	parentSession?: string,
	sessionKind: "pty" | "ssh" = "pty",
) {
	return managedAgentFixture({
		id,
		name: id,
		displayName: `Agent ${id}`,
		projectId,
		sessionId: `s-${id}`,
		sessionKind,
		runtimeBinding: managedBindingFixture({ sessionId: `s-${id}` }),
		...(parentSession
			? { runParent: { sessionId: parentSession, workspaceId: "workspace-1" } }
			: {}),
	});
}

const agents = [
	agent("coordinator", "p-app"),
	agent("worker", "p-app", "s-coordinator"),
	agent("helper", "p-app", "s-worker", "ssh"),
	agent("solo", "p-api"),
];

function rowTitles(): string[] {
	return Array.from(
		document.querySelectorAll<HTMLElement>("[data-agent-row-key]"),
	).map((row) => row.dataset.agentRowKey as string);
}

beforeEach(() => {
	useStore.setState({
		agents,
		activeSpaceId: "space-a",
		spaces: [{ id: "space-a", name: "Main" }] as Space[],
		layouts: {},
		projects: [
			{ id: "p-app", name: "app", path: "/app", kind: "local", isRepo: true },
			{ id: "p-api", name: "api", path: "/api", kind: "local", isRepo: true },
		] as Project[],
		hmuxSessionMetadata: {},
		sessionActivity: {},
		sessionAgentRuntimeState: {},
	});
	useAgentAttention.setState({
		...useAgentAttention.getInitialState(),
		displayStates: {
			coordinator: "working",
			worker: "working",
			helper: "blocked",
			solo: "waiting",
		},
		episodes: { helper: 1 },
		episodeKinds: { helper: "approval" },
	});
	useWorkViewStore.setState(WORK_VIEW_DEFAULT);
	useWindowSidebarStore.getState().setTab("work");
	navigation.revealAgent.mockReset();
});

afterEach(() => {
	cleanup();
	useWindowSidebarStore.getState().setTab("spaces");
});

describe("Work list", () => {
	it("lists the top level of each project, and what needs a person at any depth with its path", () => {
		render(<WorkPane />);
		const needsYou = screen.getByRole("region", {
			name: t("agents.nextUp.needsYou"),
		});
		expect(within(needsYou).getByText("Agent helper")).toBeTruthy();
		expect(
			within(needsYou).getByText("Agent coordinator › Agent worker"),
		).toBeTruthy();
		const app = screen.getByRole("region", { name: "app" });
		expect(within(app).getByText("Agent coordinator")).toBeTruthy();
		expect(within(app).queryByText("Agent worker")).toBeNull();
		expect(
			within(screen.getByRole("region", { name: "api" })).getByText("Agent solo"),
		).toBeTruthy();
	});

	it("expands every subtree under its manager", () => {
		render(<WorkPane />);
		act(() =>
			screen.getByRole("radio", { name: t("work.list.expandAll") }).click(),
		);
		const app = screen.getByRole("region", { name: "app" });
		expect(within(app).getByText("Agent worker")).toBeTruthy();
		expect(within(app).getByText("Agent helper")).toBeTruthy();
		expect(useWorkViewStore.getState().depth).toBe("all");
	});

	it("moves the selection with the arrow keys and selects only", () => {
		render(<WorkPane />);
		const before = useStore.getState();
		const press = (key: string) =>
			fireEvent.keyDown(document.activeElement as HTMLElement, { key });
		// With nothing selected, the arrows start from the row in focus (a
		// closed column hands focus back to its row).
		const first = document.querySelector<HTMLElement>("[data-agent-row-key]");
		first?.focus();
		expect(first?.dataset.agentRowKey).toBe("helper");
		press("ArrowDown");
		expect(useWorkViewStore.getState().selected).toBe("coordinator");
		expect(
			(document.activeElement as HTMLElement).dataset.agentRowKey,
		).toBe("coordinator");
		press("ArrowUp");
		expect(useWorkViewStore.getState().selected).toBe("helper");
		press("End");
		expect(useWorkViewStore.getState().selected).toBe("solo");
		// Selecting opens no pane, switches no Space and acknowledges nothing.
		expect(useStore.getState().activeSpaceId).toBe(before.activeSpaceId);
		expect(useWindowSidebarStore.getState().tab).toBe("work");
		expect(useAgentAttention.getState().acks).toEqual({});
		expect(navigation.revealAgent).not.toHaveBeenCalled();
		expect(rowTitles()).toContain("solo");
	});
});

describe("a person's manager choice", () => {
	function rowOf(agentId: string): HTMLElement {
		const row = document.querySelector<HTMLElement>(
			`[data-agent-row-key="${agentId}"]`,
		);
		if (!row) throw new Error(`no row for ${agentId}`);
		return row;
	}

	/** How many levels its row is indented under the group's top level. */
	function levelOf(agentId: string): number {
		const padding = rowOf(agentId).closest("li")?.style.paddingLeft ?? "";
		return padding === "" ? 0 : Number.parseInt(padding, 10) / 12;
	}

	async function moveUnder(agentId: string): Promise<string[]> {
		fireEvent.contextMenu(rowOf(agentId));
		const trigger = await screen.findByRole("menuitem", {
			name: t("agents.manager.moveUnder"),
		});
		trigger.focus();
		fireEvent.keyDown(trigger, { key: "ArrowRight" });
		await screen.findByRole("menu", { name: t("agents.manager.moveUnder") });
		const menus = screen.getAllByRole("menu");
		return within(menus[menus.length - 1])
			.getAllByRole("menuitem")
			.map((item) => item.textContent ?? "");
	}

	it("nests an agent with no recorded parent under the agent a person picks", async () => {
		useStore.setState({ agents: [...agents, agent("imported", "p-app")] });
		render(<WorkPane />);
		const app = screen.getByRole("region", { name: "app" });
		expect(within(app).getByText("Agent imported")).toBeTruthy();
		// The pointer is in the list, where a change made elsewhere waits; the
		// person's own move from the row's menu shows at once.
		const list = app.parentElement as HTMLElement;
		fireEvent.pointerEnter(list);

		// Its project's agents, never one from another project.
		expect(await moveUnder("imported")).toEqual([
			"Agent coordinator",
			"Agent worker",
			"Agent helper",
		]);
		const coordinator = screen.getByRole("menuitem", {
			name: "Agent coordinator",
		});
		fireEvent.pointerOver(coordinator);
		fireEvent.click(coordinator);

		expect(
			useStore.getState().agents.find((entry) => entry.id === "imported")
				?.managerChoice,
		).toEqual({ agentId: "coordinator" });
		expect(within(app).queryByText("Agent imported")).toBeNull();
		fireEvent.pointerLeave(list);
		act(() =>
			screen.getByRole("radio", { name: t("work.list.expandAll") }).click(),
		);
		expect(levelOf("imported")).toBe(1);
	});

	it("never offers an agent below it, and moves a Run's worker to the top level", async () => {
		useStore.setState({ agents: [...agents, agent("imported", "p-app")] });
		useWorkViewStore.setState({ depth: "all" });
		render(<WorkPane />);

		expect(levelOf("worker")).toBe(1);
		expect(await moveUnder("worker")).toEqual([
			"Agent coordinator",
			"Agent imported",
		]);
		fireEvent.keyDown(document.activeElement as HTMLElement, { key: "Escape" });
		fireEvent.keyDown(document.activeElement as HTMLElement, { key: "Escape" });

		fireEvent.contextMenu(rowOf("worker"));
		fireEvent.click(
			await screen.findByRole("menuitem", {
				name: t("agents.manager.moveToTopLevel"),
			}),
		);
		expect(
			useStore.getState().agents.find((entry) => entry.id === "worker")
				?.managerChoice,
		).toEqual({ topLevel: true });
		// What it manages comes along; its Run parent stays recorded.
		expect(levelOf("worker")).toBe(0);
		act(() =>
			screen.getByRole("radio", { name: t("work.list.topLevel") }).click(),
		);
		const app = screen.getByRole("region", { name: "app" });
		expect(within(app).getByText("Agent worker")).toBeTruthy();
		expect(within(app).queryByText("Agent helper")).toBeNull();
		expect(
			useStore.getState().agents.find((entry) => entry.id === "worker")
				?.runParent,
		).toBeDefined();
	});
});

describe("ended agents", () => {
	it("fold per project, closed, while live and unknown agents stay open", () => {
		useAgentAttention.setState({
			...useAgentAttention.getInitialState(),
			displayStates: {
				coordinator: "exited",
				worker: "exited",
				helper: "exited",
				solo: "unknown",
			},
		});
		render(<WorkPane />);
		const app = screen.getByRole("region", { name: "app" });
		const label = within(app).getByText(`${t("work.list.ended")} · 1`);
		const fold = label.closest("details") as HTMLDetailsElement;
		expect(fold.open).toBe(false);
		expect(within(fold).getByText("Agent coordinator")).toBeTruthy();
		// Nothing is removed: the whole tree is listed under its root.
		act(() => useWorkViewStore.getState().setDepth("all"));
		expect(
			within(screen.getByRole("region", { name: "app" })).getByText(
				`${t("work.list.ended")} · 3`,
			),
		).toBeTruthy();
		// Status unavailable is not an exit: it never folds.
		const api = screen.getByRole("region", { name: "api" });
		expect(within(api).queryByText(new RegExp(t("work.list.ended")))).toBeNull();
		expect(within(api).getByText("Agent solo")).toBeTruthy();
	});

	it("holds a row that ends under the pointer until the pointer leaves the list", () => {
		render(<WorkPane />);
		const app = () => screen.getByRole("region", { name: "app" });
		const list = app().parentElement as HTMLElement;
		fireEvent.pointerEnter(list);
		act(() =>
			useAgentAttention.setState({
				displayStates: {
					coordinator: "exited",
					worker: "exited",
					helper: "exited",
					solo: "waiting",
				},
			}),
		);
		// The dot already reads the exit; the row stays where it was.
		expect(within(app()).queryByText(new RegExp(t("work.list.ended")))).toBeNull();
		act(() => {
			fireEvent.pointerLeave(list);
		});
		expect(within(app()).getByText(`${t("work.list.ended")} · 1`)).toBeTruthy();
	});

	it("keeps a root open while anything it manages is still working", () => {
		useAgentAttention.setState({
			...useAgentAttention.getInitialState(),
			displayStates: {
				coordinator: "exited",
				worker: "exited",
				helper: "working",
				solo: "waiting",
			},
		});
		render(<WorkPane />);
		const app = screen.getByRole("region", { name: "app" });
		expect(within(app).queryByText(new RegExp(t("work.list.ended")))).toBeNull();
		expect(within(app).getByText("Agent coordinator")).toBeTruthy();
	});

	it("opens one project's fold without opening the others", () => {
		useAgentAttention.setState({
			...useAgentAttention.getInitialState(),
			displayStates: {
				coordinator: "exited",
				worker: "exited",
				helper: "exited",
				solo: "exited",
			},
		});
		render(<WorkPane />);
		const folds = () =>
			["app", "api"].map(
				(name) =>
					(
						within(screen.getByRole("region", { name })).getByText(
							new RegExp(t("work.list.ended")),
						).closest("details") as HTMLDetailsElement
					).open,
			);
		expect(folds()).toEqual([false, false]);
		const appFold = endedFoldKey(workGroupKey("project", "p-app"));
		const apiFold = endedFoldKey(workGroupKey("project", "p-api"));
		act(() =>
			useWorkViewStore
				.getState()
				.setFoldOpen(appFold, true, [appFold, apiFold, RESULTS_TODAY_FOLD_KEY]),
		);
		expect(folds()).toEqual([true, false]);
		// Arrow keys reach the rows of an open fold only.
		const first = document.querySelector<HTMLElement>("[data-agent-row-key]");
		first?.focus();
		fireEvent.keyDown(first as HTMLElement, { key: "End" });
		expect(useWorkViewStore.getState().selected).toBe("coordinator");
	});
});

/** A plain shell pane's Hmux Session, and the key its shell is listed by. */
const hmuxBinding = (sessionId: string) => ({
	runtime: "hmux_session_v1",
	sessionId,
	workspaceId: "workspace-1",
});
const shellKeyOf = (sessionId: string) =>
	shellNodeKey({ sessionId, workspaceId: "workspace-1" });
/** A row by its key, which a shell's quotes keep out of a plain selector. */
const rowOf = (key: string) =>
	Array.from(document.querySelectorAll<HTMLElement>("[data-agent-row-key]")).find(
		(row) => row.dataset.agentRowKey === key,
	);

describe("providers in plain shell panes", () => {
	it("lists a provider found in a shell pane in its project and leaves plain shells to Spaces", () => {
		useStore.setState({
			layouts: {
				"space-a": {
					grid: { width: 1200, height: 800 },
					panels: {
						"term:claude": {
							contentComponent: "terminal",
							params: {
								sessionId: "shell-claude",
								cwd: "/app",
								binding: hmuxBinding("hmux-claude"),
							},
						},
						"term:plain": {
							contentComponent: "terminal",
							params: {
								sessionId: "shell-plain",
								cwd: "/app",
								binding: hmuxBinding("hmux-plain"),
							},
						},
					},
				},
			},
			sessionAgent: { "shell-claude": "claude", "shell-plain": null },
		});
		render(<WorkPane />);
		const app = screen.getByRole("region", { name: "app" });
		const shell = within(app).getByText(PROVIDERS.claude.label);
		expect(rowTitles()).not.toContain(shellKeyOf("hmux-plain"));

		act(() => (shell.closest("button") as HTMLButtonElement).click());
		expect(useWorkViewStore.getState().selected).toBe(shellKeyOf("hmux-claude"));
		cleanup();
		render(<WorkMain />);
		act(() =>
			screen.getByRole("button", { name: t("work.detail.showInSpace") }).click(),
		);
		// Going to its pane brings the Spaces deck forward.
		expect(useWindowSidebarStore.getState().tab).toBe("spaces");
	});
});

describe("a lead in a plain shell pane", () => {
	// A person ran `dure run` in a plain shell: the Run records the shell's
	// Hmux Session, which no Agent owns, and no provider runs in it now.
	const shellKey = shellKeyOf("hmux-shell");
	beforeEach(() => {
		useStore.setState({
			agents: [
				...agents,
				managedAgentFixture({
					id: "started",
					name: "started",
					displayName: "Agent started",
					projectId: "p-app",
					sessionId: "s-started",
					runtimeBinding: managedBindingFixture({ sessionId: "s-started" }),
					runParent: { sessionId: "hmux-shell", workspaceId: "workspace-1" },
				}),
			],
			layouts: {
				"space-a": {
					grid: { width: 1200, height: 800 },
					panels: {
						"term:lead": {
							contentComponent: "terminal",
							params: {
								sessionId: "shell-lead",
								cwd: "/app",
								binding: hmuxBinding("hmux-shell"),
							},
						},
					},
				},
			},
			sessionAgent: { "shell-lead": null },
		});
	});

	it("lists the shell with what it started, under it when expanded", () => {
		render(<WorkPane />);
		expect(rowTitles()).toContain(shellKey);
		expect(rowTitles()).not.toContain("started");
		const shellRow = rowOf(shellKey);
		expect(shellRow?.textContent).toContain(t("agents.row.manages", { n: 1 }));
		act(() => useWorkViewStore.getState().setDepth("all"));
		const order = rowTitles();
		expect(order.indexOf("started")).toBe(order.indexOf(shellKey) + 1);
	});

	it("names the shell above the agent and the agent in the shell's detail", () => {
		useWorkViewStore.getState().select("started");
		render(<WorkMain />);
		const crumbs = screen.getByRole("navigation", {
			name: t("work.detail.managers"),
		});
		act(() => within(crumbs).getByRole("button", { name: "app" }).click());
		expect(useWorkViewStore.getState().selected).toBe(shellKey);
		const detail = screen.getByRole("region", { name: t("work.detail.label") });
		expect(
			detail.querySelector('[data-agent-row-key="started"]'),
		).toBeTruthy();
	});

	// The shell's row and its card draw a mark from the status table, as
	// every row does.
	const shellMarks = (title = "app") => {
		const row = rowOf(shellKey)?.querySelector(".agent-status-dot");
		const card = screen
			.getByRole("region", { name: title })
			.querySelector(".agent-status-dot");
		return [row, card].map((mark) => [
			mark?.getAttribute("data-agent-tone"),
			mark?.getAttribute("data-agent-fill"),
		]);
	};
	const renderShellDetail = () => {
		useWorkViewStore.getState().select(shellKey);
		render(<WorkMain />);
	};

	it("closes the shell's column, which offers no pin", () => {
		renderShellDetail();
		const shellColumn = document.querySelector<HTMLElement>(
			'[data-slot="work-column"]',
		) as HTMLElement;
		expect(
			within(shellColumn).queryByRole("button", { name: t("work.detail.pin") }),
		).toBeNull();
		fireEvent.click(
			within(shellColumn).getByRole("button", { name: t("common.close") }),
		);
		expect(useWorkViewStore.getState().selected).toBeNull();
		expect(document.querySelector('[data-slot="work-column"]')).toBeNull();
	});

	it("shows a live shell nothing reports on with the quiet mark", () => {
		renderShellDetail();
		expect(shellMarks()).toEqual([
			["rest", "solid"],
			["rest", "solid"],
		]);
	});

	it("shows the Host's state for the provider running in the shell", () => {
		useStore.setState({
			sessionAgent: { "shell-lead": "claude" },
			sessionAgentRuntimeState: {
				"shell-lead": {
					terminalEpoch: "terminal-1",
					revision: "3",
					observedThroughOutputSeq: "9",
					lifecycle: "running",
					activity: "working",
					attention: "none",
					source: "provider_event",
				},
			},
		});
		renderShellDetail();
		// A provider found in the shell names its row.
		expect(shellMarks(PROVIDERS.claude.label)).toEqual([
			["live", "solid"],
			["live", "solid"],
		]);
	});

	it("shows the hollow mark once the Host lists the shell's session ended", () => {
		useStore.setState({
			hmuxSessionMetadata: hmuxSessionMetadataFixture({
				sessionId: "hmux-shell",
				workspaceId: "workspace-1",
				sessionClass: "standalone",
				lifecycle: "exited",
			}),
		});
		renderShellDetail();
		expect(shellMarks()).toEqual([
			["neutral", "hollow"],
			["neutral", "hollow"],
		]);
	});
});

describe("Work main area", () => {
	it("shows the selected agent as its card, with a way to its Space", () => {
		useWorkViewStore.getState().select("solo");
		render(<WorkMain />);
		const detail = screen.getByRole("region", {
			name: t("work.detail.label"),
		});
		expect(within(detail).getByText("Agent solo")).toBeTruthy();
		act(() =>
			within(detail)
				.getByRole("button", { name: t("work.detail.showInSpace") })
				.click(),
		);
		expect(navigation.revealAgent).toHaveBeenCalledWith("solo");
	});

	it("carries the list itself while the sidebar is collapsed", () => {
		useWindowSidebarStore.setState({ open: false });
		try {
			render(<WorkMain />);
			expect(screen.getByRole("heading", { name: t("work.title") })).toBeTruthy();
		} finally {
			useWindowSidebarStore.setState({ open: true });
		}
	});

	it("ends the window's boot when Work is what it opens on", async () => {
		resetWindowBootForTest();
		render(<WorkMain />);
		await act(async () => {
			await new Promise((resolve) => setTimeout(resolve, 50));
		});
		expect(windowContentPainted()).toBe(true);
	});
});
