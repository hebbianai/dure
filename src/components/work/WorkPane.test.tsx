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
import { activityLabel } from "@/components/agents/StatusBits";
import * as rowFacts from "@/components/agents/useAgentRowFacts";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import { IDLE_AFTER_MS } from "@/lib/agents/agentIdle";
import {
	installAgentRestWatch,
	useAgentRests,
} from "@/lib/agents/agentRestWatch";
import {
	beginQuickDispatchIntent,
	completeQuickDispatchIntent,
	pinQuickDispatchIntentResolution,
} from "@/lib/agents/quickDispatch/quickDispatchIntent";
import { publishConversationMetadata, publishConversationTitle } from "@/lib/agents/chat/conversationPresentationState";
import { shellNodeKey } from "@/lib/agents/relations/shellRelationNodes";
import { remoteHmuxStandaloneBinding } from "@/lib/terminal/terminalBinding";
import { t } from "@/lib/i18n";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { NO_ROW_PICKS } from "@/lib/ui/rowPicks";
import { scrollMemory } from "@/lib/ui/scrollMemory";
import {
	RESULTS_TODAY_FOLD_KEY,
	workFoldKey,
	workGroupKey,
} from "@/lib/work/workViewList";
import { workListLevel } from "@/lib/work/workListFocus";
import { WORK_VIEW_DEFAULT } from "@/lib/work/workViewState";
import { useWorkViewStore } from "@/lib/work/workViewStore";
import { turnWorkPreview, workPreviewOn } from "@/lib/work/workPreview";
import {
	resetWindowBootForTest,
	WINDOW_CONTENT_PAINTED_EVENT,
} from "@/lib/workspace/boot/windowBootState";
import { useStore } from "@/store";
import {
	hmuxSessionMetadataFixture,
	managedAgentFixture,
	managedBindingFixture,
} from "@/test/agentFixtures";
import { type Agent, PROVIDERS, type Project, type Space } from "@/types";

const navigation = vi.hoisted(() => ({ revealAgent: vi.fn() }));
vi.mock("@/lib/agents/nextUpNavigation", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/agents/nextUpNavigation")>()),
	revealAgent: navigation.revealAgent,
}));
// The backend that runs the agents confirms every move.
const managerBackend = vi.hoisted(() => ({
	choose: vi.fn(async () => undefined),
}));
vi.mock("@/lib/ipc/dureAgentManager", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc/dureAgentManager")>()),
	chooseAgentManager: managerBackend.choose,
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
		conversationId: `conv-${id}`,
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

/** The summary of the fold a row sits in; none while it is in view. */
function foldOfRow(key: string): string | undefined {
	const row = Array.from(
		document.querySelectorAll<HTMLElement>("[data-agent-row-key]"),
	).find((candidate) => candidate.dataset.agentRowKey === key);
	if (!row) throw new Error(`no row ${key}`);
	return row.closest("details")?.querySelector("summary")?.textContent?.trim();
}

/** What each of a row's lines says, its meta line split at its dots. */
function rowWords(key: string, scope: ParentNode = document): string[] {
	const row = Array.from(
		scope.querySelectorAll<HTMLElement>("[data-agent-row-key]"),
	).find((candidate) => candidate.dataset.agentRowKey === key);
	if (!row) throw new Error(`no row ${key}`);
	return Array.from(row.querySelectorAll("span"))
		.filter((span) => span.children.length === 0)
		.flatMap((span) => (span.textContent ?? "").split(" · "));
}

/** How many levels a row is indented under its group's top level; its first
 * copy in `scope`. */
function levelOf(key: string, scope: ParentNode = document): number {
	const row = Array.from(
		scope.querySelectorAll<HTMLElement>("[data-agent-row-key]"),
	).find((candidate) => candidate.dataset.agentRowKey === key);
	if (!row) throw new Error(`no row ${key}`);
	const level = workListLevel(row);
	// The indent the level stands for, counted over every line around the row
	// (a fold's own line takes none).
	let indent = 0;
	for (
		let line = row.closest("li");
		line && line.closest('[data-slot="work-list"]');
		line = line.parentElement?.closest("li") ?? null
	) {
		indent += Number.parseInt(line.style.paddingLeft || "0", 10);
	}
	expect(indent).toBe(level * 12);
	return level;
}

/** The chevron that opens and closes what `title`'s row manages. */
function managedToggle(title: string, count: number, open: boolean) {
	const key = open ? "agents.row.hideManaged" : "agents.row.showManaged";
	return screen.getByRole("button", {
		name: t(count === 1 ? `${key}.one` : `${key}.other`, {
			n: count,
			name: title,
		}),
	});
}

function rowTitles(): string[] {
	return Array.from(
		document.querySelectorAll<HTMLElement>("[data-agent-row-key]"),
	).map((row) => row.dataset.agentRowKey as string);
}

/** The window's rest watch, which the App installs for its whole life. */
let stopRestWatch: () => void = () => {};

beforeEach(() => {
	// The old Work screen, until 0.3.1 removes it with these tests.
	if (workPreviewOn()) turnWorkPreview();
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
		// The solo agent was asked something a moment ago, so it is not idle.
		sessionActivity: { "s-solo": { text: "Check the API", at: Date.now() } },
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
	useWorkViewStore.setState({ ...WORK_VIEW_DEFAULT, picks: NO_ROW_PICKS });
	useWindowSidebarStore.getState().setTab("work");
	navigation.revealAgent.mockReset();
	managerBackend.choose.mockClear();
	useAgentRests.setState(useAgentRests.getInitialState());
	stopRestWatch = installAgentRestWatch();
});

afterEach(() => {
	stopRestWatch();
	cleanup();
	useBackendCompatibilityStore.setState({ backends: [] });
	useWindowSidebarStore.getState().setTab("spaces");
});

describe("Work list", () => {
	it("updates one prompt without redrawing the other agents", () => {
		const facts = vi.spyOn(rowFacts, "useAgentRowFacts");
		try {
			const pane = render(<WorkPane />);
			expect(rowTitles()).toContain("coordinator");
			facts.mockClear();
			act(() => {
				useStore.setState({
					sessionActivity: {
						"s-solo": { text: "Check the response", at: Date.now() },
					},
				});
			});
			pane.rerender(<WorkPane />);
			expect(rowWords("solo")).toContain(
				t("agents.row.asked", { prompt: "Check the response" }),
			);
			expect(new Set(facts.mock.calls.map(([id]) => id))).toEqual(new Set(["solo"]));
		} finally {
			facts.mockRestore();
		}
	});

	it("comes back where it was scrolled when it mounts again, though it had no rows at first", () => {
		scrollMemory.clear();
		const viewport = () =>
			document.querySelector<HTMLElement>(
				'[data-slot="work-list"] [data-slot="scroll-area-viewport"]',
			) as HTMLElement;
		useStore.setState({ agents: [] });
		const first = render(<WorkPane />);
		act(() => useStore.setState({ agents }));
		act(() => {
			viewport().scrollTop = 120;
			viewport().dispatchEvent(new Event("scroll"));
		});
		// The side panel closes, and opens again.
		first.unmount();
		render(<WorkPane />);
		expect(viewport().scrollTop).toBe(120);
	});

	it("says at its top which agents are starting, each until it has its row", async () => {
		localStorage.clear();
		// Still the old Work screen.
		localStorage.setItem("dure-preview-work", "off");
		const request = { promptText: "Say hello", attachmentPaths: [], projectId: "p-app", providerId: "codex" as const, accountId: null, model: null, effort: null, typedName: null, useWorktree: false };
		const remoteTarget = { hostId: "h1", path: "/srv", host: "10.0.0.1", port: 22, user: "dev", registrationGeneration: null, sshConfigAlias: null };
		useStore.setState({ sshHosts: [{ id: "h1", name: "build-box", host: "10.0.0.1", port: 22, user: "dev", auth: "auto" }] });
		render(<WorkPane />);
		const lines = () => [...document.querySelectorAll('[data-slot="work-list"] > p')].map((line) => line.textContent);
		const here = t("work.list.starting");
		const there = t("work.list.startingOn", { host: "build-box" });

		const [local, remote] = await act(async () => [
			await beginQuickDispatchIntent(request),
			await beginQuickDispatchIntent({ ...request, remoteTarget }),
		]);
		expect(lines()).toEqual([here, there]);
		// With other agents in the list too, whose rows stay.
		expect(screen.getByRole("region", { name: "app" })).toBeTruthy();

		const resolution = { resolvedName: "solo-run", resolvedBaseSha: null, resolvedSetupCommand: null };
		await act(() => pinQuickDispatchIntentResolution(local.intentId, resolution));
		const row = useStore.getState().agents[0];
		act(() => useStore.setState({ agents: [...useStore.getState().agents, { ...row, id: "new", name: "solo-run", projectId: "p-app" }] }));
		expect(lines()).toEqual([there]);

		await act(() => completeQuickDispatchIntent(remote.intentId));
		expect(lines()).toEqual([]);
	});

	it("lists each project's top level, each lead open to what it manages while that works, and what needs a person at any depth with its path", () => {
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
		// The worker works and the helper needs a person: both leads open.
		expect(levelOf("worker")).toBe(1);
		expect(within(app).getByText("Agent helper")).toBeTruthy();
		const coordinator = managedToggle("Agent coordinator", 2, true);
		expect(coordinator.getAttribute("aria-expanded")).toBe("true");
		expect(
			within(screen.getByRole("region", { name: "api" })).getByText(
				"Agent solo",
			),
		).toBeTruthy();
	});

	it("opens and closes a lead by its chevron, or by Right and Left on its row, and keeps the choice", () => {
		render(<WorkPane />);
		const app = () => screen.getByRole("region", { name: "app" });
		fireEvent.click(managedToggle("Agent coordinator", 2, true));
		expect(within(app()).queryByText("Agent worker")).toBeNull();
		expect(useWorkViewStore.getState().managerRowsOpen).toEqual({
			coordinator: false,
		});
		const closed = managedToggle("Agent coordinator", 2, false);
		expect(closed.getAttribute("aria-expanded")).toBe("false");
		// It sits beside the row, not in it: a row is a button.
		const row = document.querySelector<HTMLElement>(
			'[data-agent-row-key="coordinator"]',
		) as HTMLElement;
		expect(row.contains(closed)).toBe(false);
		expect(closed.parentElement).toBe(row.parentElement);

		// Right opens the selected lead and Left closes it; on a row that
		// manages none they do nothing.
		fireEvent.click(row);
		const list = row.closest<HTMLElement>('[tabindex="-1"]') as HTMLElement;
		fireEvent.keyDown(list, { key: "ArrowRight" });
		expect(levelOf("worker")).toBe(1);
		fireEvent.keyDown(list, { key: "ArrowLeft" });
		expect(within(app()).queryByText("Agent worker")).toBeNull();
		fireEvent.keyDown(list, { key: "ArrowRight" });
		act(() => useWorkViewStore.getState().select("helper"));
		fireEvent.keyDown(list, { key: "ArrowLeft" });
		expect(useWorkViewStore.getState().managerRowsOpen).toEqual({
			coordinator: true,
		});
		// On the chevron itself, Left and Right do the same.
		fireEvent.keyDown(managedToggle("Agent worker", 1, true), {
			key: "ArrowLeft",
		});
		expect(within(app()).queryByText("Agent helper")).toBeNull();
		expect(useWorkViewStore.getState().selected).toBe("helper");

		// Arrows from a focused chevron start at its row.
		const coordinatorToggle = managedToggle("Agent coordinator", 2, true);
		coordinatorToggle.focus();
		fireEvent.keyDown(coordinatorToggle, { key: "ArrowDown" });
		expect(useWorkViewStore.getState().selected).toBe("worker");
		// Expand all opens every lead again.
		act(() =>
			screen.getByRole("radio", { name: t("work.list.expandAll") }).click(),
		);
		expect(useWorkViewStore.getState().managerRowsOpen).toEqual({});
		expect(levelOf("helper", app())).toBe(2);
	});

	it("turns no lead by Left or Right on its copy under Needs you, or on a fold's summary", () => {
		// The helper needs a person and manages an agent that ended.
		useStore.setState({ agents: [...agents, agent("sub", "p-app", "s-helper")] });
		useAgentAttention.setState({
			displayStates: {
				...useAgentAttention.getState().displayStates,
				sub: "exited",
			},
		});
		render(<WorkPane />);
		const needsYou = screen.getByRole("region", {
			name: t("agents.nextUp.needsYou"),
		});
		const copy = needsYou.querySelector<HTMLElement>(
			'[data-agent-row-key="helper"]',
		) as HTMLElement;
		fireEvent.keyDown(copy, { key: "ArrowRight" });
		expect(useWorkViewStore.getState().managerRowsOpen).toEqual({});
		// The same keys on its row in its tree do turn it.
		const app = screen.getByRole("region", { name: "app" });
		const row = app.querySelector<HTMLElement>(
			'[data-agent-row-key="helper"]',
		) as HTMLElement;
		fireEvent.keyDown(row, { key: "ArrowRight" });
		expect(useWorkViewStore.getState().managerRowsOpen).toEqual({
			helper: true,
		});
		// A fold's summary is no row, though a lead is selected. (The helper
		// stands at the last indented level, so its fold names it.)
		act(() => useWorkViewStore.getState().select("helper"));
		const summary = within(app)
			.getByText(`· ${t("work.list.ended")} · 1`, { exact: false })
			.closest("summary") as HTMLElement;
		fireEvent.keyDown(summary, { key: "ArrowLeft" });
		expect(useWorkViewStore.getState().managerRowsOpen).toEqual({
			helper: true,
		});
	});

	it("names the manager on a fold that stands beyond the indent cap", () => {
		// helper stands at the last indented level, so its fold stands there too.
		useStore.setState({
			agents: [...agents, agent("deep", "p-app", "s-helper")],
			sessionActivity: {
				...useStore.getState().sessionActivity,
				"s-deep": { text: "Read the logs", at: Date.now() - 2 * IDLE_AFTER_MS },
			},
		});
		useAgentAttention.setState({
			displayStates: {
				...useAgentAttention.getState().displayStates,
				deep: "waiting",
			},
		});
		useWorkViewStore.setState({ managerRowsOpen: { helper: true } });
		render(<WorkPane />);
		const app = screen.getByRole("region", { name: "app" });
		const summary = within(app)
			.getByText(`· ${t("work.list.idle")} · 1`, { exact: false })
			.closest("summary") as HTMLElement;
		expect(summary.textContent).toBe(`Agent helper · ${t("work.list.idle")} · 1`);
		expect(workListLevel(summary)).toBe(2);
		expect(levelOf("helper", app)).toBe(2);
	});

	it("keeps a nested fold in sync when only the provider renames its manager", () => {
		const manager = {
			...agent("nested", "p-app"),
			displayName: undefined,
			nameSupplied: false,
			managerChoice: { agentId: "worker" },
		};
		useStore.setState({
			agents: [...agents, manager, agent("deep", "p-app", "s-nested")],
		});
		useAgentAttention.setState({
			displayStates: {
				...useAgentAttention.getState().displayStates,
				nested: "working",
				deep: "exited",
			},
		});
		useWorkViewStore.setState({ managerRowsOpen: { nested: true } });
		publishConversationTitle("nested", "First title");
		render(<WorkPane />);
		const label = (title: string) => `${title} · ${t("work.list.ended")} · 1`;
		expect(foldOfRow("deep")).toBe(label("First title"));
		act(() => publishConversationTitle("nested", "Updated title"));
		expect(foldOfRow("deep")).toBe(label("Updated title"));
	});

	it("keeps a lead whose agents all rested or ended closed until the person opens it", () => {
		useAgentAttention.setState({
			...useAgentAttention.getInitialState(),
			displayStates: {
				coordinator: "working",
				worker: "exited",
				helper: "exited",
				solo: "waiting",
			},
		});
		render(<WorkPane />);
		const app = () => screen.getByRole("region", { name: "app" });
		expect(within(app()).getByText("Agent coordinator")).toBeTruthy();
		expect(within(app()).queryByText("Agent worker")).toBeNull();
		fireEvent.click(managedToggle("Agent coordinator", 2, false));
		// Its ended worker stays folded under it.
		const fold = within(app()).getByText(`${t("work.list.ended")} · 1`);
		expect(levelOf("worker")).toBe(1);
		expect(fold.closest("details")?.open).toBe(false);
		expect(workListLevel(fold)).toBe(1);
		// The fold's own line indents its summary alone: its rows indent theirs.
		const line = fold.closest("li") as HTMLElement;
		expect(line.style.paddingLeft).toBe("");
		expect(line.style.getPropertyValue("--work-fold-indent")).toBe("12px");
		act(() => (fold.closest("details") as HTMLDetailsElement).click());
		fireEvent.click(fold.closest("summary") as HTMLElement);
		expect(levelOf("worker")).toBe(1);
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

	it("names a project once: its heading's rows and a manager's rows do not repeat it, a flat list and another project's row do", () => {
		useStore.setState({
			agents: [...agents, agent("outsider", "p-api", "s-coordinator")],
		});
		render(<WorkPane />);
		act(() =>
			screen.getByRole("radio", { name: t("work.list.expandAll") }).click(),
		);
		const app = screen.getByRole("region", { name: "app" });
		// Grouped by project, the heading says "app" for every row under it.
		expect(rowWords("coordinator", app)).not.toContain("app");
		expect(rowWords("worker", app)).not.toContain("app");
		// A worker from another project under it still says which.
		expect(rowWords("outsider", app)).toContain("api");
		// Needs you is a flat list: each row says its project.
		const needsYou = screen.getByRole("region", {
			name: t("agents.nextUp.needsYou"),
		});
		expect(rowWords("helper", needsYou)).toContain("app");

		// Ungrouped, a root says its project, and a row under a manager in the
		// same project does not.
		act(() =>
			screen.getByRole("button", { name: t("work.list.byProject") }).click(),
		);
		expect(useWorkViewStore.getState().grouping).toBe("none");
		const list = document.querySelector(
			'[data-slot="work-list"]',
		) as HTMLElement;
		expect(rowWords("coordinator", list)).toContain("app");
		expect(rowWords("worker", list)).not.toContain("app");
		expect(rowWords("outsider", list)).toContain("api");
	});

	it("says where a worker runs when its manager runs elsewhere, and when that can't be reached", () => {
		// A Run the coordinator started on the remote backend build-box (#1799).
		const remote = {
			...managedAgentFixture({
				id: "remote-worker",
				name: "remote-worker",
				displayName: "Agent remote-worker",
				projectId: "p-app",
				sessionId: "s-remote-worker",
			}),
			runtimeBinding: undefined,
			interactionProfile: {
				schemaVersion: 1,
				kind: "structured_protocol",
				backendProfileId: "build-box",
			},
			runParent: { agentId: "coordinator" },
		} as Agent;
		useStore.setState({ agents: [...agents, remote] });
		render(<WorkPane />);
		act(() =>
			screen.getByRole("radio", { name: t("work.list.expandAll") }).click(),
		);
		const app = screen.getByRole("region", { name: "app" });
		const runsOn = t("agents.row.runsOn", { location: "build-box" });
		expect(rowWords("remote-worker", app)).toContain(runsOn);
		// A worker that runs where its manager runs says nothing new.
		expect(rowWords("worker", app)).not.toContain(runsOn);
		expect(rowWords("worker", app).join(" ")).not.toContain("build-box");
		act(() =>
			useBackendCompatibilityStore.setState({
				backends: [
					{ profileId: "build-box", remote: null, kind: "unreachable" },
				],
			}),
		);
		expect(rowWords("remote-worker", app)).toEqual(
			expect.arrayContaining(
				t("agents.row.runsOnUnreachable", { location: "build-box" }).split(
					" · ",
				),
			),
		);
		// A backend whose profile pins no host key can't be reached either.
		act(() =>
			useBackendCompatibilityStore.setState({
				backends: [
					{ profileId: "build-box", remote: null, kind: "notPinned", hostId: null },
				],
			}),
		);
		expect(rowWords("remote-worker", app)).toEqual(
			expect.arrayContaining(
				t("agents.row.runsOnUnreachable", { location: "build-box" }).split(
					" · ",
				),
			),
		);
	});

	it("groups a repository's agents from every computer, and names the server on its rows", () => {
		const repositoryKey = "git.example.com/owner/app";
		const [app, api] = useStore.getState().projects;
		useStore.setState({
			projects: [
				{ ...app, repositoryKey },
				// The same name is not the same repository.
				{ ...api, name: "app" },
				{
					...app,
					id: "p-server",
					path: "/srv/app",
					kind: "ssh",
					sshHostId: "h1",
					repositoryKey,
				},
			],
			sshHosts: [
				{
					id: "h1",
					name: "Build server",
					host: "build.example.com",
					port: 22,
					user: "dev",
					auth: "auto",
				},
			],
			agents: [...agents, agent("on-server", "p-server", undefined, "ssh")],
			sessionActivity: {
				"s-solo": { text: "Check the API", at: Date.now() },
				"s-on-server": { text: "Build it", at: Date.now() },
			},
		});
		render(<WorkPane />);
		// Two headings of one name say whose each is.
		const shared = screen.getByRole("region", { name: "app · owner" });
		const namesake = screen.getByRole("region", { name: /^app · (?!owner)/ });
		const runsOn = t("agents.row.runsOn", { location: "Build server" });
		expect(rowWords("on-server", shared)).toContain(runsOn);
		expect(rowWords("coordinator", shared).join(" ")).not.toContain(
			"Build server",
		);
		expect(rowWords("solo", namesake).join(" ")).not.toContain("Build server");
		// Alone on its server, the repository needs no computer named.
		act(() =>
			useStore.setState((state) => ({
				projects: state.projects.map((project) =>
					project.id === "p-app"
						? { ...project, repositoryKey: undefined }
						: project,
				),
			})),
		);
		expect(rowWords("on-server")).not.toContain(runsOn);
		act(() => useStore.setState({ sshHosts: [] }));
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
		expect((document.activeElement as HTMLElement).dataset.agentRowKey).toBe(
			"coordinator",
		);
		press("ArrowUp");
		expect(useWorkViewStore.getState().selected).toBe("helper");
		press("End");
		expect(useWorkViewStore.getState().selected).toBe("solo");
		// Selecting opens no pane, switches no Space and acknowledges nothing.
		expect(useStore.getState().activeSpaceId).toBe(before.activeSpaceId);
		expect(useWindowSidebarStore.getState().tab).toBe("work");
		expect(useAgentAttention.getState().readMarks).toEqual({});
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
			.getAllByRole("menuitemradio")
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

		// Its project's agents, never one from another project: the ones that
		// manage others or work first, then a separator, then the rest.
		expect(await moveUnder("imported")).toEqual([
			`Agent coordinator ${activityLabel("working")}`,
			`Agent worker ${activityLabel("working")}`,
			`Agent helper ${activityLabel("blocked")}`,
		]);
		const menus = screen.getAllByRole("menu");
		const submenu = menus[menus.length - 1];
		expect(
			Array.from(
				submenu.querySelectorAll('[role="menuitemradio"], [role="separator"]'),
			).map((entry) => entry.getAttribute("role")),
		).toEqual(["menuitemradio", "menuitemradio", "separator", "menuitemradio"]);
		const coordinator = screen.getByRole("menuitemradio", {
			name: `Agent coordinator ${activityLabel("working")}`,
		});
		expect(coordinator.getAttribute("aria-checked")).toBe("false");
		fireEvent.pointerOver(coordinator);
		fireEvent.click(coordinator);

		expect(
			useStore.getState().agents.find((entry) => entry.id === "imported")
				?.managerChoice,
		).toEqual({ agentId: "coordinator" });
		// The open coordinator holds it now.
		expect(levelOf("imported")).toBe(1);
		fireEvent.pointerLeave(list);
		act(() =>
			screen.getByRole("radio", { name: t("work.list.expandAll") }).click(),
		);
		expect(levelOf("imported")).toBe(1);
	});

	it("offers a server's agent this computer's in its repository too, and says what that changes", async () => {
		const repositoryKey = "git.example.com/owner/app";
		const [app, api] = useStore.getState().projects;
		const onServer = (id: string): Agent => ({
			...agent(id, "p-server"),
			runtimeBinding: undefined,
			interactionProfile: {
				schemaVersion: 1,
				kind: "structured_protocol",
				backendProfileId: "build-box",
				interactionSessionId: `i-${id}`,
			},
		});
		useStore.setState({
			projects: [
				{ ...app, repositoryKey },
				api,
				{
					...app,
					id: "p-server",
					path: "/srv/app",
					kind: "ssh",
					sshHostId: "h1",
					repositoryKey,
				},
			],
			agents: [...agents, onServer("there"), onServer("there-too")],
			sshHosts: [
				{
					id: "h1",
					name: "Build server",
					host: "10.0.0.1",
					port: 22,
					user: "dev",
					auth: "auto",
				},
			],
		});
		render(<WorkPane />);
		expect(await moveUnder("there")).toEqual([
			"Agent there-too",
			`Agent coordinator ${activityLabel("working")}`,
			`Agent worker ${activityLabel("working")}`,
			`Agent helper ${activityLabel("blocked")}`,
		]);
		// Each group is headed by its computer, while there are two.
		expect(screen.getByText("Build server")).toBeTruthy();
		expect(screen.getByText(t("agents.manager.listedOnly"))).toBeTruthy();
		act(() => useStore.setState({ agents: [...agents, onServer("there")] }));
		expect(screen.queryByText("Build server")).toBeNull();
		expect(screen.getByText(t("agents.manager.listedOnly"))).toBeTruthy();
		fireEvent.click(
			screen.getByRole("menuitemradio", {
				name: `Agent coordinator ${activityLabel("working")}`,
			}),
		);
		expect(managerBackend.choose).toHaveBeenLastCalledWith(
			"build-box",
			["there"],
			{ agentId: "coordinator" },
			true,
		);
		expect(levelOf("there")).toBe(1);
		act(() => useStore.setState({ sshHosts: [] }));
	});

	it("keeps the list's selection while keys move through a row's menu", async () => {
		render(<WorkPane />);
		act(() => useWorkViewStore.getState().select("solo"));
		fireEvent.contextMenu(rowOf("coordinator"));
		const trigger = await screen.findByRole("menuitem", {
			name: t("agents.manager.moveUnder"),
		});
		for (const key of ["ArrowDown", "ArrowUp", "Home", "End"]) {
			fireEvent.keyDown(trigger, { key });
			expect(useWorkViewStore.getState().selected).toBe("solo");
		}
	});

	it("never offers an agent below it, and moves a Run's worker to the top level", async () => {
		useStore.setState({ agents: [...agents, agent("imported", "p-app")] });
		useWorkViewStore.setState({ depth: "all" });
		render(<WorkPane />);

		expect(levelOf("worker")).toBe(1);
		expect(await moveUnder("worker")).toEqual([
			`Agent coordinator ${activityLabel("working")}`,
			"Agent imported",
		]);
		// Its manager now carries the one-of-N mark.
		expect(
			screen
				.getByRole("menuitemradio", {
					name: `Agent coordinator ${activityLabel("working")}`,
				})
				.getAttribute("aria-checked"),
		).toBe("true");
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
		expect(levelOf("worker", app)).toBe(0);
		expect(levelOf("helper", app)).toBe(1);
		expect(
			useStore.getState().agents.find((entry) => entry.id === "worker")
				?.runParent,
		).toBeDefined();
	});
});

describe("picking agents to move together", () => {
	const batch = ["a1", "a2", "a3"].map((id) => agent(id, "p-app"));
	function rowOf(agentId: string): HTMLElement {
		const row = document.querySelector<HTMLElement>(
			`[data-agent-row-key="${agentId}"]`,
		);
		if (!row) throw new Error(`no row for ${agentId}`);
		return row;
	}
	const managerChoiceOf = (agentId: string) =>
		useStore.getState().agents.find((entry) => entry.id === agentId)
			?.managerChoice;
	const picked = () =>
		Array.from(
			document.querySelectorAll<HTMLElement>(
				"[data-agent-row-key][data-picked]",
			),
		).map((row) => row.dataset.agentRowKey);

	async function openMoveUnder(agentId: string, label: string) {
		fireEvent.contextMenu(rowOf(agentId));
		const trigger = await screen.findByRole("menuitem", { name: label });
		trigger.focus();
		fireEvent.keyDown(trigger, { key: "ArrowRight" });
		return screen.findByRole("menu", { name: label });
	}

	it("picks a range with Shift-click and single rows with Cmd/Ctrl-click, leaving the selection", () => {
		useStore.setState({ agents: [...agents, ...batch] });
		render(<WorkPane />);
		fireEvent.click(rowOf("a1"));
		expect(useWorkViewStore.getState().selected).toBe("a1");
		expect(picked()).toEqual([]);

		fireEvent.click(rowOf("a3"), { shiftKey: true });
		expect(picked()).toEqual(["a1", "a2", "a3"]);
		// Adjacent picks are one surface; a gap splits it.
		const runs = () =>
			["a1", "a2", "a3"].map((key) => rowOf(key).dataset.picked);
		expect(runs()).toEqual(["first", "middle", "last"]);
		fireEvent.click(rowOf("a2"), { metaKey: true });
		expect(picked()).toEqual(["a1", "a3"]);
		expect(runs()).toEqual(["alone", undefined, "alone"]);
		fireEvent.click(rowOf("solo"), { ctrlKey: true });
		expect(picked()).toEqual(["a1", "a3", "solo"]);
		// Picking changes nothing the detail shows.
		expect(useWorkViewStore.getState().selected).toBe("a1");

		// Esc lets them go. WebKit focuses no button on a click, so the list
		// itself takes focus and receives the key.
		const list = rowOf("a1").closest<HTMLElement>('[tabindex="-1"]');
		expect(list?.contains(rowOf("solo"))).toBe(true);
		fireEvent.keyDown(list as HTMLElement, { key: "Escape" });
		expect(picked()).toEqual([]);
		fireEvent.click(rowOf("a2"), { metaKey: true });
		expect(picked()).toEqual(["a2"]);
		fireEvent.click(rowOf("a3"));
		expect(picked()).toEqual([]);
		expect(useWorkViewStore.getState().selected).toBe("a3");
	});

	it("ranges from the copy clicked when a row is drawn twice", () => {
		// The blocked helper is drawn under Needs you and again in its group.
		useWorkViewStore.setState({ depth: "all" });
		render(<WorkPane />);
		const copies = document.querySelectorAll<HTMLElement>(
			'[data-agent-row-key="helper"]',
		);
		expect(copies).toHaveLength(2);
		fireEvent.click(rowOf("solo"));
		fireEvent.click(copies[1], { shiftKey: true });
		expect([...useWorkViewStore.getState().picks.keys].sort()).toEqual([
			"helper",
			"solo",
		]);
	});

	it("moves every picked agent under the agent a person picks, in one change", async () => {
		useStore.setState({ agents: [...agents, ...batch] });
		render(<WorkPane />);
		fireEvent.click(rowOf("a1"), { metaKey: true });
		fireEvent.click(rowOf("a3"), { metaKey: true });

		// From a picked row the menu names how many it moves, and offers none of them.
		const submenu = await openMoveUnder(
			"a3",
			t("agents.manager.moveManyUnder", { n: 2 }),
		);
		expect(
			within(submenu)
				.getAllByRole("menuitemradio")
				.map((item) => item.textContent),
		).toEqual([
			`Agent coordinator ${activityLabel("working")}`,
			`Agent worker ${activityLabel("working")}`,
			`Agent helper ${activityLabel("blocked")}`,
			"Agent a2",
		]);
		const updates = vi.fn();
		const unsubscribe = useStore.subscribe(updates);
		const coordinator = within(submenu).getByRole("menuitemradio", {
			name: `Agent coordinator ${activityLabel("working")}`,
		});
		fireEvent.pointerOver(coordinator);
		fireEvent.click(coordinator);
		unsubscribe();

		expect(updates).toHaveBeenCalledTimes(1);
		expect(managerBackend.choose).toHaveBeenCalledExactlyOnceWith(
			"local",
			["a1", "a3"],
			{ agentId: "coordinator" },
			false,
		);
		expect(managerChoiceOf("a1")).toEqual({ agentId: "coordinator" });
		expect(managerChoiceOf("a3")).toEqual({ agentId: "coordinator" });
		expect(managerChoiceOf("a2")).toBeUndefined();
		expect(useWorkViewStore.getState().picks.keys.size).toBe(0);
		const app = screen.getByRole("region", { name: "app" });
		// Under the open coordinator now, beside the worker.
		expect(levelOf("a1")).toBe(1);
		expect(levelOf("a3")).toBe(1);
		expect(levelOf("a2")).toBe(0);
		expect(within(app).getByText("Agent a2")).toBeTruthy();
	});

	it("moves only the row right-clicked when it is not picked", async () => {
		useStore.setState({ agents: [...agents, ...batch] });
		render(<WorkPane />);
		fireEvent.click(rowOf("a1"), { metaKey: true });
		fireEvent.click(rowOf("a3"), { metaKey: true });

		await openMoveUnder("a2", t("agents.manager.moveUnder"));
		fireEvent.click(screen.getByRole("menuitemradio", { name: "Agent a1" }));
		expect(managerChoiceOf("a2")).toEqual({ agentId: "a1" });
		expect(managerChoiceOf("a1")).toBeUndefined();
	});

	it("names each candidate's state in words so needs-you and waiting do not differ only by colour", async () => {
		useStore.setState({
			agents: [...agents, agent("imported", "p-app"), agent("idle", "p-app")],
		});
		useAgentAttention.setState((state) => ({
			...state,
			displayStates: {
				...state.displayStates,
				idle: "waiting",
				worker: "input",
			},
		}));
		render(<WorkPane />);

		await openMoveUnder("imported", t("agents.manager.moveUnder"));
		expect(
			screen.getByRole("menuitemradio", {
				name: `Agent worker ${activityLabel("input")}`,
			}),
		).toBeTruthy();
		expect(
			screen.getByRole("menuitemradio", {
				name: `Agent helper ${activityLabel("blocked")}`,
			}),
		).toBeTruthy();
		expect(
			screen.getByRole("menuitemradio", {
				name: `Agent idle ${activityLabel("waiting")}`,
			}),
		).toBeTruthy();
	});

	it("offers no manager across projects, and takes them all to the top level", async () => {
		useWorkViewStore.setState({ depth: "all" });
		render(<WorkPane />);
		fireEvent.click(rowOf("worker"), { metaKey: true });
		fireEvent.click(rowOf("solo"), { metaKey: true });

		fireEvent.contextMenu(rowOf("solo"));
		const under = await screen.findByRole("menuitem", {
			name: t("agents.manager.moveManyUnder", { n: 2 }),
		});
		expect(under.getAttribute("aria-disabled")).toBe("true");
		fireEvent.click(
			screen.getByRole("menuitem", {
				name: t("agents.manager.moveManyToTopLevel", { n: 2 }),
			}),
		);
		expect(managerChoiceOf("worker")).toEqual({ topLevel: true });
		expect(managerChoiceOf("solo")).toEqual({ topLevel: true });
	});

	it("lets a picked row go when it leaves the screen", () => {
		useWorkViewStore.setState({ depth: "all" });
		render(<WorkPane />);
		fireEvent.click(rowOf("worker"), { metaKey: true });
		fireEvent.click(rowOf("solo"), { metaKey: true });
		act(() =>
			screen.getByRole("radio", { name: t("work.list.topLevel") }).click(),
		);
		// The coordinator stays open while its worker works.
		expect([...useWorkViewStore.getState().picks.keys]).toEqual([
			"worker",
			"solo",
		]);
		fireEvent.click(managedToggle("Agent coordinator", 2, true));
		expect([...useWorkViewStore.getState().picks.keys]).toEqual(["solo"]);
	});
});

describe("ended and idle agents", () => {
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
		// Its root stays closed: nothing under it works.
		expect(within(fold).queryByText("Agent worker")).toBeNull();
		// Nothing is removed: the whole tree is listed under its root.
		act(() => useWorkViewStore.getState().setDepth("all"));
		const all = within(screen.getByRole("region", { name: "app" }))
			.getByText(`${t("work.list.ended")} · 3`)
			.closest("details") as HTMLDetailsElement;
		expect(within(all).getByText("Agent worker")).toBeTruthy();
		expect(within(all).getByText("Agent helper")).toBeTruthy();
		// Status unavailable is not an exit: it never folds.
		const api = screen.getByRole("region", { name: "api" });
		expect(
			within(api).queryByText(new RegExp(t("work.list.ended"))),
		).toBeNull();
		expect(within(api).getByText("Agent solo")).toBeTruthy();
	});

	it("hides ended agents nobody can resume without deleting their records (#2181)", () => {
		const unrecorded = { ...agent("unrecorded", "p-app"), conversationId: undefined };
		const noCheckout = { ...agent("no-checkout", "p-app"), worktreePath: "" };
		const goneProject = agent("gone-project", "p-gone");
		const resumable = agent("resumable", "p-app");
		useStore.setState({
			agents: [unrecorded, noCheckout, goneProject, resumable],
		});
		useAgentAttention.setState({
			...useAgentAttention.getInitialState(),
			displayStates: {
				unrecorded: "exited",
				"no-checkout": "exited",
				"gone-project": "exited",
				resumable: "exited",
			},
		});
		render(<WorkPane />);
		const app = screen.getByRole("region", { name: "app" });
		const fold = within(app)
			.getByText(`${t("work.list.ended")} · 1`)
			.closest("details") as HTMLDetailsElement;
		expect(within(fold).getByText("Agent resumable")).toBeTruthy();
		expect(within(fold).queryByText("Agent unrecorded")).toBeNull();
		expect(within(fold).queryByText("Agent no-checkout")).toBeNull();
		expect(screen.queryByText("Agent gone-project")).toBeNull();
		// Records stay intact in the store.
		expect(useStore.getState().agents.map((entry) => entry.id)).toEqual([
			"unrecorded",
			"no-checkout",
			"gone-project",
			"resumable",
		]);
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
		expect(
			within(app()).queryByText(new RegExp(t("work.list.ended"))),
		).toBeNull();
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
		expect(
			within(app).queryByText(new RegExp(t("work.list.ended"))),
		).toBeNull();
		expect(within(app).getByText("Agent coordinator")).toBeTruthy();
	});

	it("folds a project's agents resting since over an hour ago under Idle, most recently active first", () => {
		const now = Date.now();
		const hoursAgo = (hours: number) => now - hours * 60 * 60 * 1000;
		useStore.setState({
			agents: [
				agent("lead", "p-app"),
				agent("old", "p-app"),
				agent("unavailable", "p-app"),
				agent("recent", "p-app"),
				agent("asked", "p-app"),
				agent("gone", "p-app"),
			],
			sessionActivity: {
				"s-lead": { text: "Lead the batch", at: hoursAgo(5) },
				"s-old": { text: "Read the brief", at: hoursAgo(9) },
				"s-recent": { text: "Read the grammar brief", at: hoursAgo(2) },
				"s-asked": { text: "Measure the latency", at: now },
				// Imported from provider history, as on the founder's machine:
				// Status unavailable, dated by its transcript.
				"s-unavailable": { text: "Read the signing brief", at: hoursAgo(16) },
			},
		});
		useAgentAttention.setState({
			...useAgentAttention.getInitialState(),
			displayStates: {
				lead: "working",
				old: "waiting",
				unavailable: "unknown",
				recent: "waiting",
				asked: "waiting",
				gone: "exited",
			},
		});
		render(<WorkPane />);
		const app = screen.getByRole("region", { name: "app" });
		const idle = within(app)
			.getByText(`${t("work.list.idle")} · 3`)
			.closest("details") as HTMLDetailsElement;
		expect(idle.open).toBe(false);
		const keysIn = (root: Element, folded = true) =>
			Array.from(root.querySelectorAll<HTMLElement>("[data-agent-row-key]"))
				.filter((row) => folded || !row.closest("details"))
				.map((row) => row.dataset.agentRowKey);
		// Working and recently asked stay in view, whatever their last activity.
		expect(keysIn(app, false)).toEqual(["lead", "asked"]);
		expect(keysIn(idle)).toEqual(["recent", "old", "unavailable"]);
		// The ended agent folds into Ended, below Idle.
		const folds = Array.from(app.querySelectorAll("details")).map((fold) =>
			fold.querySelector("summary")?.textContent?.trim(),
		);
		expect(folds).toEqual([
			`${t("work.list.idle")} · 3`,
			`${t("work.list.ended")} · 1`,
		]);
	});

	it("keeps an agent waiting for its first prompt in view until it has rested for an hour", () => {
		vi.useFakeTimers();
		try {
			useStore.setState({
				agents: [agent("lead", "p-app"), agent("fresh", "p-app")],
				sessionActivity: {},
			});
			useAgentAttention.setState({
				...useAgentAttention.getInitialState(),
				displayStates: { lead: "working", fresh: "waiting" },
			});
			render(<WorkPane />);
			expect(foldOfRow("fresh")).toBeUndefined();
			act(() => {
				vi.advanceTimersByTime(IDLE_AFTER_MS - 60_000);
			});
			expect(foldOfRow("fresh")).toBeUndefined();
			act(() => {
				vi.advanceTimersByTime(2 * 60_000);
			});
			expect(foldOfRow("fresh")).toBe(`${t("work.list.idle")} · 1`);
		} finally {
			cleanup();
			vi.useRealTimers();
		}
	});

	it("keeps an agent nothing has reported on in view for its first hour after launch", () => {
		vi.useFakeTimers();
		try {
			useStore.setState({
				agents: [agent("lead", "p-app"), agent("unobserved", "p-app")],
				sessionActivity: {},
			});
			useAgentAttention.setState({
				...useAgentAttention.getInitialState(),
				displayStates: { lead: "working", unobserved: "unknown" },
			});
			render(<WorkPane />);
			expect(foldOfRow("unobserved")).toBeUndefined();
			act(() => {
				vi.advanceTimersByTime(IDLE_AFTER_MS - 60_000);
			});
			expect(foldOfRow("unobserved")).toBeUndefined();
			act(() => {
				vi.advanceTimersByTime(2 * 60_000);
			});
			expect(foldOfRow("unobserved")).toBe(`${t("work.list.idle")} · 1`);
		} finally {
			cleanup();
			vi.useRealTimers();
		}
	});

	it("goes on timing a rest when the list mounts again", () => {
		vi.useFakeTimers();
		try {
			useStore.setState({
				agents: [agent("lead", "p-app"), agent("fresh", "p-app")],
				sessionActivity: {},
			});
			useAgentAttention.setState({
				...useAgentAttention.getInitialState(),
				displayStates: { lead: "working", fresh: "waiting" },
			});
			render(<WorkPane />);
			act(() => {
				vi.advanceTimersByTime(IDLE_AFTER_MS - 60_000);
			});
			cleanup();
			render(<WorkPane />);
			expect(foldOfRow("fresh")).toBeUndefined();
			act(() => {
				vi.advanceTimersByTime(2 * 60_000);
			});
			expect(foldOfRow("fresh")).toBe(`${t("work.list.idle")} · 1`);
		} finally {
			cleanup();
			vi.useRealTimers();
		}
	});

	it("reads the lifecycle only while the state is unknown", () => {
		const fiveHoursAgo = Date.now() - 5 * IDLE_AFTER_MS;
		useStore.setState({
			agents: [
				agent("lead", "p-app"),
				agent("starting", "p-app"),
				agent("background", "p-app"),
			],
			// A Chat Run presented in the background keeps "connecting".
			agentActivity: { starting: "connecting", background: "connecting" },
			sessionActivity: {
				"s-starting": { text: "Profile the attach path", at: fiveHoursAgo },
				"s-background": { text: "Read the release notes", at: fiveHoursAgo },
			},
		});
		useAgentAttention.setState({
			...useAgentAttention.getInitialState(),
			displayStates: {
				lead: "working",
				starting: "unknown",
				background: "waiting",
			},
		});
		render(<WorkPane />);
		expect(foldOfRow("starting")).toBeUndefined();
		expect(foldOfRow("background")).toBe(`${t("work.list.idle")} · 1`);
	});

	it("dates an agent by its provider conversation alone, and brings it back when the conversation moves", () => {
		const now = Date.now();
		const conversed = (id: string) => ({
			...agent(id, "p-app"),
			conversationId: `conversation-${id}`,
		});
		const publish = (id: string, at: number) =>
			publishConversationMetadata(id, `conversation-${id}`, {
				title: null,
				activityAt: new Date(at).toISOString(),
			});
		useStore.setState({
			agents: [
				agent("lead", "p-app"),
				conversed("cv-oldest"),
				conversed("cv-recent"),
				conversed("cv-older"),
			],
			sessionActivity: {},
		});
		useAgentAttention.setState({
			...useAgentAttention.getInitialState(),
			displayStates: {
				lead: "working",
				"cv-oldest": "waiting",
				"cv-recent": "waiting",
				"cv-older": "waiting",
			},
		});
		publish("cv-oldest", now - 9 * IDLE_AFTER_MS);
		publish("cv-recent", now - 5 * 60_000);
		publish("cv-older", now - 3 * IDLE_AFTER_MS);
		render(<WorkPane />);
		const app = screen.getByRole("region", { name: "app" });
		const idleRows = () =>
			Array.from(app.querySelectorAll("details"))
				.filter((fold) =>
					fold
						.querySelector("summary")
						?.textContent?.startsWith(t("work.list.idle")),
				)
				.flatMap((fold) =>
					Array.from(
						fold.querySelectorAll<HTMLElement>("[data-agent-row-key]"),
					).map((row) => row.dataset.agentRowKey),
				);
		expect(foldOfRow("cv-recent")).toBeUndefined();
		expect(idleRows()).toEqual(["cv-older", "cv-oldest"]);

		act(() => publish("cv-oldest", Date.now()));
		expect(foldOfRow("cv-oldest")).toBeUndefined();
		expect(idleRows()).toEqual(["cv-older"]);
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
						within(screen.getByRole("region", { name }))
							.getByText(new RegExp(t("work.list.ended")))
							.closest("details") as HTMLDetailsElement
					).open,
			);
		expect(folds()).toEqual([false, false]);
		const appFold = workFoldKey("ended", workGroupKey("project", "p-app"));
		const apiFold = workFoldKey("ended", workGroupKey("project", "p-api"));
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
	Array.from(
		document.querySelectorAll<HTMLElement>("[data-agent-row-key]"),
	).find((row) => row.dataset.agentRowKey === key);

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
		// Resting with no prompt seen yet: in view, not in a closed fold
		// (getByText also finds a row inside one).
		expect(foldOfRow(shellKeyOf("hmux-claude"))).toBeUndefined();
		expect(rowTitles()).not.toContain(shellKeyOf("hmux-plain"));

		act(() => (shell.closest("button") as HTMLButtonElement).click());
		expect(useWorkViewStore.getState().selected).toBe(
			shellKeyOf("hmux-claude"),
		);
		cleanup();
		render(<WorkMain />);
		act(() =>
			screen
				.getByRole("button", { name: t("work.detail.showInSpace") })
				.click(),
		);
		// Going to its pane brings the Spaces deck forward.
		expect(useWindowSidebarStore.getState().tab).toBe("spaces");
	});

	it("names the server of a shell whose repository is on several computers", () => {
		const repositoryKey = "git.example.com/owner/app";
		const [app] = useStore.getState().projects;
		useStore.setState({
			projects: [
				{ ...app, repositoryKey },
				{
					...app,
					id: "p-server",
					path: "/srv/app",
					kind: "ssh",
					sshHostId: "h1",
					repositoryKey,
				},
			],
			sshHosts: [
				{
					id: "h1",
					name: "Build server",
					host: "build.example.com",
					port: 22,
					user: "dev",
					auth: "auto",
				},
			],
			layouts: {
				"space-a": {
					grid: { width: 1200, height: 800 },
					panels: {
						"ssh:claude": {
							contentComponent: "ssh",
							params: {
								hostId: "h1",
								sessionId: "shell-server",
								cwd: "/srv/app",
								binding: remoteHmuxStandaloneBinding(
									"hmux-server",
									"workspace-1",
									"h1",
									"nonce",
								),
							},
						},
					},
				},
			},
			sessionAgent: { "shell-server": "claude" },
		});
		render(<WorkPane />);
		expect(rowOf(shellKeyOf("hmux-server"))?.textContent).toContain(
			t("agents.row.runsOn", { location: "Build server" }),
		);
		act(() => useStore.setState({ sshHosts: [] }));
	});
});

/** A plain shell pane on its own Hmux Session. */
const shellPane = (sessionId: string, hmux: string) => ({
	contentComponent: "terminal",
	params: { sessionId, cwd: "/app", binding: hmuxBinding(hmux) },
});
/** What the Host reports for the provider in a shell pane's session. */
const shellRuntime = (sessionId: string, activity: "working" | "waiting") => ({
	[sessionId]: {
		terminalEpoch: "terminal-1",
		revision: activity === "working" ? "3" : "4",
		observedThroughOutputSeq: "9",
		lifecycle: "running" as const,
		activity,
		attention: "none" as const,
		source: "provider_event" as const,
	},
});

describe("idle providers in plain shell panes", () => {
	it("keeps a shell asked minutes ago in view and folds one asked over an hour ago", () => {
		const now = Date.now();
		useStore.setState({
			layouts: {
				"space-a": {
					grid: { width: 1200, height: 800 },
					panels: {
						"term:recent": shellPane("shell-recent", "hmux-recent"),
						"term:old": shellPane("shell-old", "hmux-old"),
					},
				},
			},
			sessionAgent: { "shell-recent": "claude", "shell-old": "codex" },
			sessionActivity: {
				"s-solo": { text: "Check the API", at: now },
				"shell-recent": { text: "Fix the build", at: now - 5 * 60_000 },
				"shell-old": { text: "Read the logs", at: now - 2 * IDLE_AFTER_MS },
			},
		});
		render(<WorkPane />);
		expect(foldOfRow(shellKeyOf("hmux-recent"))).toBeUndefined();
		expect(foldOfRow(shellKeyOf("hmux-old"))).toBe(
			`${t("work.list.idle")} · 1`,
		);
	});

	it("keeps a shell in view for an hour after a long turn ends", () => {
		vi.useFakeTimers();
		try {
			useStore.setState({
				layouts: {
					"space-a": {
						grid: { width: 1200, height: 800 },
						panels: { "term:long": shellPane("shell-long", "hmux-long") },
					},
				},
				sessionAgent: { "shell-long": "claude" },
				// Asked two hours ago; the turn ran until now.
				sessionActivity: {
					"s-solo": { text: "Check the API", at: Date.now() },
					"shell-long": {
						text: "Migrate the tables",
						at: Date.now() - 2 * IDLE_AFTER_MS,
					},
				},
				sessionAgentRuntimeState: shellRuntime("shell-long", "working"),
			});
			const shell = shellKeyOf("hmux-long");
			render(<WorkPane />);
			expect(foldOfRow(shell)).toBeUndefined();
			act(() =>
				useStore.setState({
					sessionAgentRuntimeState: shellRuntime("shell-long", "waiting"),
				}),
			);
			expect(foldOfRow(shell)).toBeUndefined();
			act(() => {
				vi.advanceTimersByTime(IDLE_AFTER_MS - 60_000);
			});
			expect(foldOfRow(shell)).toBeUndefined();
			act(() => {
				vi.advanceTimersByTime(2 * 60_000);
			});
			expect(foldOfRow(shell)).toBe(`${t("work.list.idle")} · 1`);
		} finally {
			cleanup();
			vi.useRealTimers();
		}
	});

	it("times a turn from its end though no Work list was open when it ended", () => {
		vi.useFakeTimers();
		try {
			useStore.setState({
				layouts: {
					"space-a": {
						grid: { width: 1200, height: 800 },
						panels: {
							"term:quiet": shellPane("shell-quiet", "hmux-quiet"),
							"term:spaces": shellPane("shell-spaces", "hmux-spaces"),
						},
					},
				},
				sessionAgent: { "shell-quiet": "claude", "shell-spaces": "codex" },
				// Both were asked two hours ago, from Spaces.
				sessionActivity: {
					"s-solo": { text: "Check the API", at: Date.now() },
					"shell-quiet": {
						text: "Port the parser",
						at: Date.now() - 2 * IDLE_AFTER_MS,
					},
					"shell-spaces": {
						text: "Migrate the tables",
						at: Date.now() - 2 * IDLE_AFTER_MS,
					},
				},
				sessionAgentRuntimeState: {
					...shellRuntime("shell-quiet", "working"),
					...shellRuntime("shell-spaces", "working"),
				},
			});
			// One ends three hours before Work opens, the other half an hour
			// before.
			useStore.setState({
				sessionAgentRuntimeState: {
					...shellRuntime("shell-quiet", "waiting"),
					...shellRuntime("shell-spaces", "working"),
				},
			});
			vi.advanceTimersByTime(2.5 * IDLE_AFTER_MS);
			useStore.setState({
				sessionAgentRuntimeState: {
					...shellRuntime("shell-quiet", "waiting"),
					...shellRuntime("shell-spaces", "waiting"),
				},
			});
			vi.advanceTimersByTime(IDLE_AFTER_MS / 2);
			render(<WorkPane />);
			expect(foldOfRow(shellKeyOf("hmux-quiet"))).toBe(
				`${t("work.list.idle")} · 1`,
			);
			expect(foldOfRow(shellKeyOf("hmux-spaces"))).toBeUndefined();
			act(() => {
				vi.advanceTimersByTime(IDLE_AFTER_MS / 2 - 60_000);
			});
			expect(foldOfRow(shellKeyOf("hmux-spaces"))).toBeUndefined();
			act(() => {
				vi.advanceTimersByTime(2 * 60_000);
			});
			expect(foldOfRow(shellKeyOf("hmux-spaces"))).toBe(
				`${t("work.list.idle")} · 2`,
			);
		} finally {
			cleanup();
			vi.useRealTimers();
		}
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

	it("lists the shell with what it started under it, closed by its chevron", () => {
		render(<WorkPane />);
		const shellRow = rowOf(shellKey);
		expect(shellRow?.textContent).toContain(t("agents.row.manages", { n: 1 }));
		// Nothing has reported on the agent yet, so the shell stays open.
		let order = rowTitles();
		expect(order.indexOf("started")).toBe(order.indexOf(shellKey) + 1);
		const toggle = shellRow?.parentElement?.querySelector<HTMLElement>(
			'[data-slot="agent-row-managed-toggle"]',
		);
		expect(toggle?.getAttribute("aria-expanded")).toBe("true");
		fireEvent.click(toggle as HTMLElement);
		expect(rowTitles()).toContain(shellKey);
		expect(rowTitles()).not.toContain("started");
		act(() => useWorkViewStore.getState().setDepth("all"));
		order = rowTitles();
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
		expect(detail.querySelector('[data-agent-row-key="started"]')).toBeTruthy();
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

	it("shows a live shell nothing reports on with the quiet mark and names no state on its card", () => {
		renderShellDetail();
		expect(shellMarks()).toEqual([
			["rest", "solid"],
			["rest", "solid"],
		]);
		const card = screen.getByRole("region", { name: "app" });
		expect(card.textContent).not.toContain(activityLabel("waiting"));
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
		// A provider found in the shell names its row and its card names the state.
		expect(shellMarks(PROVIDERS.claude.label)).toEqual([
			["live", "solid"],
			["live", "solid"],
		]);
		expect(
			screen.getByRole("region", { name: PROVIDERS.claude.label }).textContent,
		).toContain(activityLabel("working"));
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
		expect(screen.getByRole("region", { name: "app" }).textContent).toContain(
			activityLabel("exited"),
		);
	});

	it("folds under Idle an hour after the Host lists its session ended, though its provider last read working", () => {
		vi.useFakeTimers();
		try {
			const hoursAgo = (hours: number) => Date.now() - hours * IDLE_AFTER_MS;
			useStore.setState({
				sessionAgent: { "shell-lead": "claude" },
				sessionAgentRuntimeState: shellRuntime("shell-lead", "working"),
				sessionActivity: {
					"s-solo": { text: "Check the API", at: Date.now() },
					"shell-lead": { text: "Run the batch", at: hoursAgo(3) },
					"s-started": { text: "Read the brief", at: hoursAgo(3) },
				},
			});
			// What it started has rested for hours.
			useAgentAttention.setState({
				displayStates: {
					...useAgentAttention.getState().displayStates,
					started: "waiting",
				},
			});
			// The session ends; the provider's last report still reads working.
			useStore.setState({
				hmuxSessionMetadata: hmuxSessionMetadataFixture({
					sessionId: "hmux-shell",
					workspaceId: "workspace-1",
					sessionClass: "standalone",
					lifecycle: "exited",
				}),
			});
			render(<WorkPane />);
			expect(foldOfRow(shellKey)).toBeUndefined();
			act(() => {
				vi.advanceTimersByTime(IDLE_AFTER_MS + 60_000);
			});
			expect(foldOfRow(shellKey)).toBe(`${t("work.list.idle")} · 1`);
		} finally {
			cleanup();
			vi.useRealTimers();
		}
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

	describe("with the side panel closed", () => {
		beforeEach(() => useWindowSidebarStore.setState({ open: false }));
		afterEach(() => useWindowSidebarStore.setState({ open: true }));
		const list = () => document.querySelector('[data-slot="work-list"]');
		const columnOf = (key: string) =>
			document.querySelector<HTMLElement>(
				`[data-work-column="${CSS.escape(key)}"]`,
			);

		it("closes the list, and the columns take the space", () => {
			useWorkViewStore.setState({ pinned: ["worker"], selected: "solo" });
			render(<WorkMain />);
			expect(list()).toBeNull();
			expect([columnOf("worker"), columnOf("solo")]).not.toContain(null);
		});

		it("shows the list when no column is open, its rows as their words", () => {
			// What the agent was asked reads without Markdown's marks.
			useStore.setState({
				sessionActivity: {
					"s-solo": { text: "Check **the API**", at: Date.now() },
				},
			});
			render(<WorkMain />);
			expect(list()).toBeTruthy();
			expect(
				screen.queryByRole("region", { name: t("work.detail.label") }),
			).toBeNull();
			expect(rowWords("solo")).toContain(
				t("agents.row.asked", { prompt: "Check the API" }),
			);
		});

		it("hands focus from a row picked there to its column, and back when it closes", () => {
			render(<WorkMain />);
			act(() => (rowOf("solo") as HTMLElement).click());
			expect(list()).toBeNull();
			const column = columnOf("solo") as HTMLElement;
			expect(document.activeElement).toBe(column);

			fireEvent.keyDown(column, { key: "Escape" });
			expect(useWorkViewStore.getState().selected).toBeNull();
			expect(document.activeElement).toBe(rowOf("solo"));
		});

		it("hands focus to the column beside a closed one", () => {
			useWorkViewStore.setState({ pinned: ["worker"], selected: "solo" });
			render(<WorkMain />);
			fireEvent.keyDown(columnOf("solo") as HTMLElement, { key: "Escape" });
			expect(document.activeElement).toBe(columnOf("worker"));
		});
	});

	it("keeps the columns, and focus in them, when the side panel opens and closes", () => {
		useWorkViewStore.getState().select("solo");
		render(<WorkMain />);
		const column = document.querySelector<HTMLElement>(
			'[data-work-column="solo"]',
		) as HTMLElement;
		act(() => column.focus());
		act(() => useWindowSidebarStore.getState().toggle());
		act(() => useWindowSidebarStore.getState().toggle());
		// The same column, so its composer's unsent draft stays.
		expect(column.isConnected).toBe(true);
		expect(document.activeElement).toBe(column);
	});

	describe("the selected column, as the side panel opens and closes", () => {
		/** Columns 352px wide side by side, the detail `width` wide. */
		const COLUMN_PX = 352;
		let width = 0;
		const watched: { target: Element; resized: () => void }[] = [];
		const scroller = () =>
			document.querySelector('[data-work-column="solo"]')
				?.parentElement as HTMLElement;
		const resize = (next: number) => {
			width = next;
			for (const { target, resized } of watched) {
				if (target === scroller()) act(() => resized());
			}
		};
		beforeEach(() => {
			watched.length = 0;
			vi.stubGlobal(
				"ResizeObserver",
				class {
					readonly resized: () => void;
					constructor(resized: () => void) {
						this.resized = resized;
					}
					observe(target: Element) {
						watched.push({ target, resized: this.resized });
					}
					unobserve() {}
					disconnect() {}
				},
			);
			vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockImplementation(
				() => width,
			);
			vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(
				function (this: Element) {
					const column = this.closest("[data-work-column]");
					const parent = column?.parentElement;
					const at = parent ? [...parent.children].indexOf(column) : 0;
					const left =
						column && parent ? at * COLUMN_PX - parent.scrollLeft : 0;
					return {
						left,
						width: column ? COLUMN_PX : width,
					} as DOMRect;
				},
			);
		});
		afterEach(() => {
			vi.unstubAllGlobals();
			vi.restoreAllMocks();
		});

		it("is whole after a toggle when it was whole before", () => {
			// Three columns fit with the panel closed.
			width = 1100;
			useWindowSidebarStore.setState({ open: false });
			useWorkViewStore.setState({
				pinned: ["coordinator", "worker"],
				selected: "solo",
			});
			render(<WorkMain />);
			expect(scroller().scrollLeft).toBe(0);

			// Opening the panel narrows the detail: the selection, last, comes
			// whole into view, the pinned columns before it in their order.
			act(() => useWindowSidebarStore.setState({ open: true }));
			resize(800);
			expect(scroller().scrollLeft).toBe(3 * COLUMN_PX - 800);

			// A column the person scrolled partly away stays where they left it.
			act(() => {
				scroller().scrollLeft = 0;
				scroller().dispatchEvent(new Event("scroll"));
			});
			resize(700);
			expect(scroller().scrollLeft).toBe(0);
		});

		it("is whole after a toggle when moving a pin brought it whole into view", () => {
			width = 704;
			useWorkViewStore.setState({
				pinned: ["coordinator", "worker", "solo"],
				selected: "solo",
			});
			render(<WorkMain />);
			// The person scrolls back to the start, which cuts it.
			act(() => {
				scroller().scrollLeft = 0;
				scroller().dispatchEvent(new Event("scroll"));
			});
			// Moving a pin past it brings it whole into view, with no scroll.
			act(() => useWorkViewStore.getState().movePin("worker", 1));
			resize(500);
			expect(scroller().scrollLeft).toBe(2 * COLUMN_PX - 500);
		});

		it("shows the only column from its start", () => {
			width = 600;
			useWorkViewStore.getState().select("solo");
			render(<WorkMain />);
			act(() => {
				scroller().scrollLeft = 40;
			});
			resize(300);
			expect(scroller().scrollLeft).toBe(0);
		});
	});

	it("ends the window's boot when Work is what it opens on", async () => {
		resetWindowBootForTest();
		const heard = vi.fn();
		document.addEventListener(WINDOW_CONTENT_PAINTED_EVENT, heard);
		try {
			render(<WorkMain />);
			await act(async () => {
				await new Promise((resolve) => setTimeout(resolve, 50));
			});
			expect(heard).toHaveBeenCalledOnce();
		} finally {
			document.removeEventListener(WINDOW_CONTENT_PAINTED_EVENT, heard);
		}
	});
});
