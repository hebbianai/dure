// @vitest-environment jsdom

import {
	act,
	cleanup,
	fireEvent,
	render,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ActivityRail } from "@/components/sidebar/ActivityRail";
import type { DurePluginViewContainer } from "@/lib/plugins/durePlugins";
import type { DurePluginPermissionSnapshot } from "@/lib/ipc/plugins";
import { isIssueTrackerPermissionEnabled } from "@/lib/plugins/issueTrackerClaimConfiguration";
import { pluginSidebarContainerKey } from "@/lib/plugins/pluginSidebarSelection";
import { normalizeRailViewMarks } from "@/lib/sidebar/railViews";
import { useAgentAttention } from "@/lib/agents/agentAttentionStore";
import type { DirectConversation } from "@/lib/team/direct/directConversations";
import { conversationKey } from "@/lib/team/teamModel";
import { useTeamUnread } from "@/lib/team/teamUnreadStore";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { setLang, t } from "@/lib/i18n";
import { AppUpdate } from "@/lib/ipc/appUpdateFeed";
import { AppUpdateSession } from "@/lib/platform/appUpdateSession";
import { useFailedStarts } from "@/lib/work/failedStartStore";
import { useWorkListChoices } from "@/lib/work/workListStore";
import { readWorkConversationList } from "@/lib/work/workRows";
import { changeRow, noChoices } from "@/lib/work/workSections";
import { useStore } from "@/store";
import {
	agentFixture,
	hmuxSessionMetadataFixture,
	managedAgentFixture,
} from "@/test/agentFixtures";
import {
	closeUpdateCard,
	resetUpdateNotices,
	updateNoticeSnapshot,
	upsertUpdateNotice,
} from "@/lib/updates/updateNotice";

const backend = vi.hoisted(() => ({
	schedules: [] as unknown[],
	listSchedules: vi.fn(),
}));
vi.mock("@/lib/ipc/dureSchedule", () => ({
	createScheduleClient: () => ({ list: backend.listSchedules }),
}));

const permissionMocks = vi.hoisted(() => ({
	permission: null as DurePluginPermissionSnapshot | null,
	usePluginsEnabled: vi.fn(),
}));
const windows = vi.hoisted(() => ({ isMainWindow: vi.fn(() => true) }));
const teamSpace = vi.hoisted(() => ({ shown: false }));
vi.mock("@/components/team/TeamSpaceRoot", () => ({
	useChannelsTabShown: () => teamSpace.shown,
}));

vi.mock("@/lib/workspace/window/windows", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/workspace/window/windows")>()),
	isMainWindow: windows.isMainWindow,
}));

// The person's conversations with their agents, as the direct list last read
// them: Work counts an exit while the person's message waits for its agent.
const direct = vi.hoisted(() => ({ rows: [] as DirectConversation[], watch: vi.fn(() => () => {}) }));
vi.mock("@/lib/team/direct/appDirectConversations", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/team/direct/appDirectConversations")>()),
	watchDirectConversations: direct.watch,
	directConversations: () => ({
		getState: () => ({
			rows: direct.rows,
			unread: 0,
			asking: 0,
			sources: [{ profile: "local", state: "ready" }],
			more: false,
		}),
		subscribe: () => () => undefined,
		workspaceOf: () => undefined,
	}),
}));

vi.mock("@/lib/plugins/usePluginPermissionWorkspace", () => ({
	usePluginsEnabled: permissionMocks.usePluginsEnabled,
}));

function setPermission(enabled: boolean) {
	permissionMocks.permission = {
		enabled,
		plan_comparison: "matches_reviewed_plan",
	} as DurePluginPermissionSnapshot;
}

const beadsContainer = {
	plugin: { manifest: { id: "dure.beads" } },
	contributionId: "dure.beads.views",
	container: {
		id: "dure.beads.issues",
		location: "primary_sidebar",
		title: { default: "Beads" },
		icon: "list_todo",
	},
	views: [{ id: "dure.beads.issues.list" }],
} as DurePluginViewContainer;

const githubContainer = {
	...beadsContainer,
	plugin: {
		...beadsContainer.plugin,
		manifest: { ...beadsContainer.plugin.manifest, id: "dure.github" },
	},
	contributionId: "dure.github.views",
	container: {
		...beadsContainer.container,
		id: "dure.github.issues",
		title: { default: "GitHub", translations: {} },
		icon: "github" as const,
	},
} as DurePluginViewContainer;

describe("ActivityRail", () => {
	it("opens Automations from the collapsed rail in Pro", () => {
		useWindowSidebarStore.setState({ open: false, tab: "spaces" });
		render(<ActivityRail onOpenSettings={vi.fn()} />);
		act(() => screen.getByRole("button", { name: t("automations.title") }).click());
		expect(useWindowSidebarStore.getState().tab).toBe("automations");
		expect(useWindowSidebarStore.getState().open).toBe(true);
	});

	beforeEach(() => {
		windows.isMainWindow.mockReturnValue(true);
		setPermission(true);
		// The real rule over the mocked receipt: on, and the reviewed plan.
		permissionMocks.usePluginsEnabled.mockImplementation(
			(pluginIds: readonly string[], workspaceRoot: string | null) =>
				new Set(
					workspaceRoot && isIssueTrackerPermissionEnabled(permissionMocks.permission)
						? pluginIds
						: [],
				),
		);
		// The rail's full surface set is the pro experience of an install that
		// saved before the rail had marks, which keeps every icon (#2847); a
		// rail nobody arranged has its own cases below, and so has basic-mode
		// folding.
		useStore.setState((state) => ({
			uiPrefs: {
				...state.uiPrefs,
				interfaceMode: "pro" as const,
				railViews: normalizeRailViewMarks(undefined, true),
			},
			focusCtx: { cwd: "/work/repo", source: "local", label: "repo" },
		}));
	});
	afterEach(() => {
		cleanup();
		vi.unstubAllEnvs();
		useWindowSidebarStore.setState({ open: true, tab: "spaces" });
		resetUpdateNotices();
		permissionMocks.usePluginsEnabled.mockReset();
		useStore.setState({ focusCtx: null });
	});

	// 접었다 펴는 동안 선택된 아이콘이 바뀌면 안 된다 — 배경도, 글자색도.
	// 예전에는 접힘 전용 표면(--background)으로 내려가서 접을 때마다 아이콘
	// 칩만 어두워졌다. 클래스 문자열을 통째로 비교하므로 색·배경·테두리 중
	// 무엇이 갈라지든 잡힌다.
	it("접어도 선택된 아이콘의 표면과 글자색이 그대로다", () => {
		const activeTab = useWindowSidebarStore.getState().tab;
		const label = { spaces: "스페이스", recovery: "세션", files: "파일" }[
			activeTab as string
		];
		if (!label) return; // 기본 탭이 바뀌면 이 단언은 의미가 없다

		useWindowSidebarStore.setState({ open: true });
		render(<ActivityRail onOpenSettings={vi.fn()} />);
		const opened = screen.getByRole("button", { name: label }).className;
		cleanup();

		useWindowSidebarStore.setState({ open: false });
		render(<ActivityRail onOpenSettings={vi.fn()} />);
		const collapsed = screen.getByRole("button", { name: label }).className;

		expect(collapsed).toBe(opened);
		expect(collapsed).toContain("text-sidebar-foreground");
	});

	it("leads the main window's rail with Work, which switches the main view", () => {
		useWindowSidebarStore.setState({ open: true });
		useWindowSidebarStore.getState().setTab("files");
		render(<ActivityRail onOpenSettings={vi.fn()} />);
		const items = screen.getAllByRole("button");
		expect(items[0].getAttribute("aria-label")).toBe(t("work.title"));
		act(() => screen.getByRole("button", { name: t("work.title") }).click());
		expect(useWindowSidebarStore.getState().tab).toBe("work");
		// Revealing Spaces returns to the tab Spaces was last shown with.
		act(() => useWindowSidebarStore.getState().showSpaces());
		expect(useWindowSidebarStore.getState().tab).toBe("files");
	});

	it("leaves Work out of other windows' rails", () => {
		windows.isMainWindow.mockReturnValue(false);
		render(<ActivityRail onOpenSettings={vi.fn()} />);
		expect(screen.queryByRole("button", { name: t("work.title") })).toBeNull();
	});

	it("badges the Work item with what Work's rows wait on, and Spaces with every agent the needs-person map holds", () => {
		const previous = useStore.getState();
		useStore.setState({
			agents: [
				agentFixture({ id: "a1" }),
				agentFixture({ id: "a2" }),
				agentFixture({ id: "a3" }),
				managedAgentFixture({ id: "a4" }),
			],
			hmuxSessionMetadata: hmuxSessionMetadataFixture({
				failure: {
					correlationId: "failure_1",
					sessionId: "session-1",
					workspaceId: "workspace-1",
					terminalEpoch: "terminal-1",
					code: "provider_exited",
					phase: "provider_runtime",
					summary: "Managed provider exited with status 1.",
					exitKind: "provider_error",
					exitCode: 1,
					occurredUnixMs: "1700000000000",
					retryPosture: "never",
				},
			}),
		});
		// An agent no longer registered is never counted.
		useAgentAttention.setState({
			displayStates: {
				a1: "blocked",
				a2: "input",
				a3: "working",
				a4: "exited",
				gone: "error",
			},
		});
		try {
			render(<ActivityRail onOpenSettings={vi.fn()} />);
			// a4's provider exited on its own with no message of the person's
			// waiting for it: Work's row stays plain, so Work doesn't count it
			// (#3407).
			const workItem = screen.getByRole("button", {
				name: /작업 · 주의 필요 2개/,
			});
			expect(workItem.textContent).toContain("2");
			expect(screen.getByRole("button", { name: "스페이스" }).textContent).toBe("");
			// a1 waits with its words unread: it adds 1, not 2 (#2970).
			act(() => useTeamUnread.setState({ agents: 1, unreadFrom: ["a1"] }));
			expect(
				screen.getByRole("button", {
					name: `${t("work.title")} · ${t("spaces.rail.needsAttention", { n: 1 })}, ${t("team.rail.unread", { count: 1 })}`,
				}).textContent,
			).toBe("2");
			act(() => useTeamUnread.setState({ agents: 0, unreadFrom: [] }));
			cleanup();
			// The person's message to a4 is its newest: the exit cut it off, and
			// Work counts it.
			direct.rows = [
				{
					conversation: "dm-a4",
					kind: "dm",
					with: [{ principal: "p-a4", kind: "agent", agentId: "a4" }],
					newest: { seq: 2, atMs: 1_000, author: "p-person", text: "", files: 0 },
					unread: 0,
					lastReadSeq: 2,
					key: "local dm-a4",
					source: { profile: "local" },
					notSent: false,
				},
			];
			render(<ActivityRail onOpenSettings={vi.fn()} />);
			expect(screen.getByRole("button", { name: /작업 · 주의 필요 3개/ }).textContent).toContain("3");
			cleanup();
			direct.rows = [];
			// A window without Work keeps the count on Spaces, whose rows keep
			// the exit's notice.
			windows.isMainWindow.mockReturnValue(false);
			render(<ActivityRail onOpenSettings={vi.fn()} />);
			expect(
				screen.getByRole("button", { name: /스페이스 · 주의 필요 3개/ }).textContent,
			).toContain("3");
		} finally {
			useAgentAttention.setState({ displayStates: {} });
			useStore.setState({
				agents: previous.agents,
				hmuxSessionMetadata: previous.hmuxSessionMetadata,
			});
		}
	});

	it("keeps the Spaces item silent when no session needs a human", () => {
		render(<ActivityRail onOpenSettings={vi.fn()} />);
		const spacesItem = screen.getByRole("button", { name: "스페이스" });
		expect(spacesItem.textContent).toBe("");
	});

	it("badges Channels with the unread direct messages and mentions", () => {
		teamSpace.shown = true;
		try {
			useTeamUnread.setState({ channels: 0, agents: 0, unreadFrom: [] });
			render(<ActivityRail onOpenSettings={vi.fn()} />);
			expect(screen.getByRole("button", { name: t("team.title") }).textContent).toBe("");
			act(() => useTeamUnread.setState({ channels: 4 }));
			const channels = screen.getByRole("button", {
				name: `${t("team.title")} · ${t("team.rail.unread", { count: 4 })}`,
			});
			expect(channels.textContent).toBe("4");
			act(() => useTeamUnread.setState({ channels: 140 }));
			expect(
				screen.getByRole("button", { name: new RegExp(`^${t("team.title")} · `) }).textContent,
			).toBe("99");
		} finally {
			teamSpace.shown = false;
			useTeamUnread.setState({ channels: 0, agents: 0, unreadFrom: [] });
		}
	});

	it("counts what agents told the person on Work, where it is read, and on Channels only without Work", () => {
		teamSpace.shown = true;
		try {
			useTeamUnread.setState({ channels: 1, agents: 2 });
			render(<ActivityRail onOpenSettings={vi.fn()} />);
			const work = screen.getByRole("button", {
				name: `${t("work.title")} · ${t("team.rail.unread", { count: 2 })}`,
			});
			expect(work.textContent).toBe("2");
			expect(
				screen.getByRole("button", { name: `${t("team.title")} · ${t("team.rail.unread", { count: 1 })}` })
					.textContent,
			).toBe("1");
			cleanup();
			windows.isMainWindow.mockReturnValue(false);
			render(<ActivityRail onOpenSettings={vi.fn()} />);
			expect(
				screen.getByRole("button", { name: `${t("team.title")} · ${t("team.rail.unread", { count: 3 })}` })
					.textContent,
			).toBe("3");
		} finally {
			teamSpace.shown = false;
			useTeamUnread.setState({ channels: 0, agents: 0, unreadFrom: [] });
		}
	});

	it("leaves hidden local words off Channels without watching backends in a window without Work", () => {
		windows.isMainWindow.mockReturnValue(false);
		direct.watch.mockClear();
		teamSpace.shown = true;
		try {
			direct.rows = [{
				conversation: "dm", kind: "dm", with: [{ principal: "p", kind: "agent", agentId: "worker" }],
				newest: { seq: 2, atMs: 1, author: "p", text: "Done", files: 0 },
				unread: 2, lastReadSeq: 0, key: "local dm", source: { profile: "local" }, notSent: false,
			}];
			useTeamUnread.setState({
				channels: 1, agents: 2, unreadFrom: ["worker"],
				personal: new Map([[conversationKey("local", "dm"), { unread: 2, lastSeq: 2, agentId: "worker" }]]),
			});
			const row = readWorkConversationList().rows.find((row) => row.direct)!;
			direct.rows = [];
			render(<ActivityRail onOpenSettings={vi.fn()} />);
			expect(direct.watch).not.toHaveBeenCalled();
			const channels = screen.getByRole("button", { name: new RegExp(`^${t("team.title")}`) });
			expect(channels.textContent).toBe("3");
			act(() => useWorkListChoices.setState(changeRow(noChoices, row, { operation: "hide" })));
			expect(channels.textContent).toBe("1");
			act(() => useWorkListChoices.setState(noChoices));
			expect(channels.textContent).toBe("3");
		} finally {
			cleanup();
			teamSpace.shown = false;
			direct.rows = [];
			useWorkListChoices.setState(noChoices);
			useTeamUnread.setState(useTeamUnread.getInitialState(), true);
		}
	});

	it("does not expose retired search or decision inbox rail items", () => {
		render(
			<ActivityRail onOpenSettings={vi.fn()} />,
		);

		expect(screen.queryByRole("button", { name: "검색" })).toBeNull();
		expect(screen.getByRole("button", { name: "스페이스" })).toBeTruthy();
		expect(screen.queryByRole("button", { name: "결정함" })).toBeNull();
	});

	it("names Dure alone and counts one tool or several updates", () => {
		setLang("en");
		try {
			const app = new AppUpdateSession("dure.app", new AppUpdate({
				rid: 1, currentVersion: "0.3.77", version: "0.3.78",
			}), async () => {});
			app.publish();
			render(<ActivityRail onOpenSettings={vi.fn()} />);
			const mark = screen.getByRole("button", { name: "Dure 0.3.78 is ready" });
			const tool = () => upsertUpdateNotice({
				sourceRef: "tool", revision: "1", title: "Tool", description: "", impact: "",
				primaryAction: { label: "Update", progressLabel: "Updating", completion: "resolve", run: vi.fn() },
			});
			act(tool);
			expect(mark.getAttribute("aria-label")).toBe("2 updates need action");
			act(() => { resetUpdateNotices(); tool(); });
			expect(screen.getByRole("button", { name: "1 update needs action" })).toBeTruthy();
		} finally {
			setLang("ko");
		}
	});

	it("names the installed Dure version when only a restart remains", () => {
		upsertUpdateNotice({
			sourceRef: "dure.app", revision: "1", importance: "application",
			appRelease: { version: "0.3.78", installed: true },
			title: "Card", description: "", impact: "",
			primaryAction: { label: "Restart", progressLabel: "Restarting", completion: "retain", run: vi.fn() },
		});
		render(<ActivityRail onOpenSettings={vi.fn()} />);
		expect(screen.getByRole("button", { name: "Dure 0.3.78 설치됨" })).toBeTruthy();
	});

	it("marks a waiting update and opens and closes its card", () => {
		act(() => {
			upsertUpdateNotice({
				sourceRef: "source.fixture",
				revision: "v1",
				title: "Update available",
				description: "Dure v1 is ready.",
				impact: "No session interruption",
				primaryAction: {
					label: "Update",
					progressLabel: "Updating…",
					completion: "resolve",
					run: vi.fn(),
				},
			});
		});
		render(<ActivityRail onOpenSettings={vi.fn()} />);

		const updateButton = screen.getByRole("button", {
			name: "조치가 필요한 업데이트 1개",
		});
		expect(updateButton).toBeTruthy();

		expect(updateNoticeSnapshot().open).toBe(false);
		act(() => updateButton.click());
		expect(updateNoticeSnapshot().open).toBe(true);
		expect(updateButton.getAttribute("aria-expanded")).toBe("true");
		// With the card on screen the mark puts it away; the count stays.
		act(() => updateButton.click());
		expect(updateNoticeSnapshot()).toMatchObject({ open: false, unresolvedCount: 1 });
		// The card's own Close leaves the mark too.
		act(() => updateButton.click());
		act(closeUpdateCard);
		expect(
			screen.getByRole("button", {
				name: "조치가 필요한 업데이트 1개",
			}),
		).toBeTruthy();
	});

	it.each(["disabled", "unconfigured", "no_workspace"])(
		"keeps GitHub visible and selectable when %s while Beads remains hidden",
		(state) => {
			setPermission(false);
			if (state === "unconfigured") permissionMocks.permission = null;
			if (state === "no_workspace") useStore.setState({ focusCtx: null });
			useWindowSidebarStore.setState({ open: false, tab: "spaces" });
			render(
				<ActivityRail
					onOpenSettings={vi.fn()}
					pluginContainers={[githubContainer, beadsContainer]}
				/>,
			);
			const button = screen.getByRole("button", { name: "GitHub" });
			expect(button.innerHTML).toContain("M9 18c-4.51 2-5-2-7-2");
			expect(screen.queryByRole("button", { name: "Beads" })).toBeNull();
			act(() => button.click());
			expect(useWindowSidebarStore.getState().pluginSelection?.containerKey).toBe(
				pluginSidebarContainerKey(githubContainer),
			);
			expect(useWindowSidebarStore.getState().tab).toBe("plugin");
			expect(useWindowSidebarStore.getState().open).toBe(true);
		},
	);

	it("shows contributed plugin views separately from plugin management", () => {
		render(
			<ActivityRail
				onOpenSettings={vi.fn()}
				pluginContainers={[beadsContainer]}
			/>,
		);

		expect(screen.getAllByRole("button", { name: "플러그인" })).toHaveLength(1);
		expect(screen.getByRole("button", { name: "Beads" })).toBeTruthy();
		expect(screen.queryByRole("button", { name: "에이전트 계정" })).toBeNull();
	});

	it.each(["unconfigured", "disabled", "review_changed"])(
		"hides a %s plugin while keeping plugin management available",
		(state) => {
			setPermission(false);
			if (state === "unconfigured") permissionMocks.permission = null;
			if (state === "review_changed") {
				permissionMocks.permission = {
					enabled: true,
					plan_comparison: "changed_since_review",
				} as DurePluginPermissionSnapshot;
			}
			render(<ActivityRail onOpenSettings={vi.fn()} pluginContainers={[beadsContainer]} />);
			expect(screen.queryByRole("button", { name: "Beads" })).toBeNull();
			expect(screen.getByRole("button", { name: t("common.plugin") })).toBeTruthy();
		},
	);

	it("shows and removes the plugin button as workspace enablement changes", () => {
		setPermission(false);
		const view = <ActivityRail onOpenSettings={vi.fn()} pluginContainers={[beadsContainer]} />;
		const rendered = render(view);
		expect(screen.queryByRole("button", { name: "Beads" })).toBeNull();
		setPermission(true);
		rendered.rerender(<ActivityRail onOpenSettings={vi.fn()} pluginContainers={[beadsContainer]} />);
		expect(screen.getByRole("button", { name: "Beads" })).toBeTruthy();
		setPermission(false);
		rendered.rerender(<ActivityRail onOpenSettings={vi.fn()} pluginContainers={[beadsContainer]} />);
		expect(screen.queryByRole("button", { name: "Beads" })).toBeNull();
	});

	it("resolves permission against the focused workspace and never a remote path", () => {
		render(<ActivityRail onOpenSettings={vi.fn()} pluginContainers={[beadsContainer]} />);
		expect(permissionMocks.usePluginsEnabled).toHaveBeenLastCalledWith(
			["dure.beads"], "/work/repo",
		);
		act(() => useStore.setState({
			focusCtx: { cwd: "/work/other", source: "local", label: "other" },
		}));
		expect(permissionMocks.usePluginsEnabled).toHaveBeenLastCalledWith(
			["dure.beads"], "/work/other",
		);
		act(() => useStore.setState({
			focusCtx: { cwd: "/work/other", source: "ssh", hostId: "remote", label: "remote" },
		}));
		expect(permissionMocks.usePluginsEnabled).toHaveBeenLastCalledWith(
			["dure.beads"], null,
		);
		expect(screen.queryByRole("button", { name: "Beads" })).toBeNull();
		act(() => useStore.setState({ focusCtx: null }));
		expect(screen.queryByRole("button", { name: "Beads" })).toBeNull();
	});

	it("opens the selected contributed container through the generic plugin tab", () => {
		useWindowSidebarStore.setState({ open: true, tab: "spaces" });
		render(
			<ActivityRail
				onOpenSettings={vi.fn()}
				pluginContainers={[beadsContainer]}
			/>,
		);

		screen.getByRole("button", { name: "Beads" }).click();
		expect(useWindowSidebarStore.getState().pluginSelection?.containerKey).toBe(
			pluginSidebarContainerKey(beadsContainer),
		);
		expect(useWindowSidebarStore.getState().tab).toBe("plugin");
	});

	it("keeps equal container ids from separate view contributions selectable", () => {
		const alternate = {
			...beadsContainer,
			contributionId: "dure.beads.alternate-views",
			container: {
				...beadsContainer.container,
				title: { default: "Beads alternate" },
			},
		} as DurePluginViewContainer;
		render(
			<ActivityRail
				onOpenSettings={vi.fn()}
				pluginContainers={[beadsContainer, alternate]}
			/>,
		);

		screen.getByRole("button", { name: "Beads alternate" }).click();
		expect(useWindowSidebarStore.getState().pluginSelection?.containerKey).toBe(
			pluginSidebarContainerKey(alternate),
		);
});

	it("draws Source control with the branch glyph, not the GitHub mark", () => {
		// The panel is the app's own git — worktrees, branches, commits — so its
		// symbol is the branch. The octocat means the GitHub service and stays
		// with GitHub-specific surfaces (owner decision 2026-09-03).
		useWindowSidebarStore.setState({ open: true, tab: "spaces" });
		render(<ActivityRail onOpenSettings={vi.fn()} />);
		const button = screen.getByRole("button", {
			name: t("common.sourceControl"),
		});
		const glyph = button.querySelector("svg");
		expect(glyph?.getAttribute("class")).toContain("lucide-git-branch");
		expect(button.innerHTML).not.toContain("M9 18c-4.51 2-5-2-7-2");
	});

	it("folds optional rail tabs in basic mode while keeping Sessions and Source control visible", () => {
		useStore.setState((state) => ({
			uiPrefs: { ...state.uiPrefs, interfaceMode: "basic" as const },
		}));
		useWindowSidebarStore.setState({ open: true, tab: "automations" });
		render(<ActivityRail onOpenSettings={vi.fn()} />);

		// Source control is core, not a pro surface (owner decision 2026-09-03).
		expect(
			screen.getByRole("button", { name: t("common.sourceControl") }),
		).toBeTruthy();
		// Work, the overview of every agent, is never folded.
		expect(screen.getByRole("button", { name: t("work.title") })).toBeTruthy();
		expect(
			screen.getByRole("button", { name: t("common.session") }),
		).toBeTruthy();
		expect(
			screen.getByRole("button", { name: t("common.plugin") }),
		).toBeTruthy();
		// The persisted Automations selection reads as spaces: the chip moves
		// with the panel instead of leaving no tab selected.
		expect(
			screen.getByRole("button", { name: /스페이스|Space/ }).getAttribute(
				"aria-pressed",
			),
		).toBe("true");
	});

	it("keeps a persisted Sessions selection active in basic mode", () => {
		useStore.setState((state) => ({
			uiPrefs: { ...state.uiPrefs, interfaceMode: "basic" as const },
		}));
		useWindowSidebarStore.setState({ open: true, tab: "recovery" });
		render(<ActivityRail onOpenSettings={vi.fn()} />);

		expect(
			screen
				.getByRole("button", { name: t("common.session") })
				.getAttribute("aria-pressed"),
		).toBe("true");
		expect(
			screen
				.getByRole("button", { name: /스페이스|Space/ })
				.getAttribute("aria-pressed"),
		).toBe("false");
	});

	it.each(["basic", "production"])("opens and toggles SSH without existing hosts under %s policy", (policy) => {
		if (policy === "production") vi.stubEnv("PROD", true);
		useStore.setState((state) => ({
			uiPrefs: { ...state.uiPrefs, interfaceMode: "basic" as const },
			sshHosts: [],
			projects: [],
		}));
		useWindowSidebarStore.setState({ open: false, tab: "spaces" });
		render(<ActivityRail onOpenSettings={vi.fn()} />);

		const ssh = screen.getByRole("button", { name: "SSH" });
		act(() => ssh.click());
		expect(useWindowSidebarStore.getState().tab).toBe("ssh");
		expect(useWindowSidebarStore.getState().open).toBe(true);
		expect(ssh.getAttribute("aria-pressed")).toBe("true");
		expect(ssh.getAttribute("aria-expanded")).toBe("true");
		act(() => ssh.click());
		expect(useWindowSidebarStore.getState().tab).toBe("ssh");
		expect(useWindowSidebarStore.getState().open).toBe(false);
		expect(ssh.getAttribute("aria-pressed")).toBe("true");
		expect(ssh.getAttribute("aria-expanded")).toBe("false");
	});
	describe("on a rail nobody arranged (#2847)", () => {
		beforeEach(() => {
			backend.schedules = [];
			backend.listSchedules.mockReset();
			backend.listSchedules.mockImplementation(async () => ({
				schedules: backend.schedules,
			}));
			useStore.setState((state) => ({
				uiPrefs: { ...state.uiPrefs, railViews: {} },
				sshHosts: [],
			}));
			useWindowSidebarStore.setState({ open: true, tab: "spaces" });
		});

		const railNames = () =>
			screen.getAllByRole("button").map((button) => button.getAttribute("aria-label"));
		const openMore = async () => {
			fireEvent.pointerDown(screen.getByRole("button", { name: t("sidebar.rail.more") }), {
				button: 0,
				ctrlKey: false,
				pointerType: "mouse",
			});
			return (await screen.findAllByRole("menuitem")).map((item) => item.textContent);
		};

		it("starts with Work, Spaces, Files, Source Control, More and Settings", () => {
			setPermission(false);
			render(
				<ActivityRail
					onOpenSettings={vi.fn()}
					pluginContainers={[githubContainer, beadsContainer]}
				/>,
			);
			expect(railNames()).toEqual([
				t("work.title"),
				t("common.space"),
				t("common.file"),
				t("common.sourceControl"),
				t("sidebar.rail.more"),
				t("sidebar.rail.settings"),
			]);
		});

		it("lists the rest in More by name, Sessions included, and keeps the one chosen", async () => {
			useWindowSidebarStore.setState({ open: false, tab: "spaces" });
			render(
				<ActivityRail
					onOpenSettings={vi.fn()}
					pluginContainers={[githubContainer]}
				/>,
			);
			expect(await openMore()).toEqual([
				t("common.session"),
				"SSH",
				t("automations.title"),
				"GitHub",
				t("common.plugin"),
			]);
			fireEvent.click(screen.getByRole("menuitem", { name: t("common.session") }));
			expect(useWindowSidebarStore.getState()).toMatchObject({ tab: "recovery", open: true });
			expect(useStore.getState().uiPrefs.railViews.recovery).toBe("shown");
			expect(screen.getByRole("button", { name: t("common.session") })).toBeTruthy();

			expect(await openMore()).toContain("GitHub");
			fireEvent.click(screen.getByRole("menuitem", { name: "GitHub" }));
			expect(useWindowSidebarStore.getState().pluginSelection?.containerKey).toBe(
				pluginSidebarContainerKey(githubContainer),
			);
			expect(useWindowSidebarStore.getState().tab).toBe("plugin");
			expect(screen.getByRole("button", { name: "GitHub" })).toBeTruthy();
		});

		it("hides an icon from its right-click menu and brings it back from More", async () => {
			render(<ActivityRail onOpenSettings={vi.fn()} />);
			fireEvent.contextMenu(screen.getByRole("button", { name: t("common.file") }));
			fireEvent.click(await screen.findByRole("menuitem", { name: t("sidebar.rail.hide") }));
			await waitFor(() =>
				expect(screen.queryByRole("button", { name: t("common.file") })).toBeNull(),
			);
			expect(useStore.getState().uiPrefs.railViews.files).toBe("hidden");
			expect(await openMore()).toContain(t("common.file"));
			fireEvent.click(screen.getByRole("menuitem", { name: t("common.file") }));
			expect(screen.getByRole("button", { name: t("common.file") })).toBeTruthy();
		});

		it("adds SSH with the first server and keeps it once the server is gone", () => {
			render(<ActivityRail onOpenSettings={vi.fn()} />);
			expect(screen.queryByRole("button", { name: "SSH" })).toBeNull();
			const host = { id: "dev", name: "dev", host: "192.0.2.10", port: 22, user: "me" };
			act(() => useStore.setState({ sshHosts: [host as never] }));
			expect(screen.getByRole("button", { name: "SSH" })).toBeTruthy();
			expect(useStore.getState().uiPrefs.railViews.ssh).toBe("shown");
			act(() => useStore.setState({ sshHosts: [] }));
			expect(screen.getByRole("button", { name: "SSH" })).toBeTruthy();
		});

		it("adds Automations with the first schedule", async () => {
			backend.schedules = [{ id: "nightly" }];
			render(<ActivityRail onOpenSettings={vi.fn()} />);
			expect(
				await screen.findByRole("button", { name: t("automations.title") }),
			).toBeTruthy();
			expect(useStore.getState().uiPrefs.railViews).toMatchObject({
				automations: "shown",
			});
		});

		it("counts on Automations the schedules that wait for an answer about their folder (#3460)", () => {
			render(<ActivityRail onOpenSettings={vi.fn()} />);
			const waiting = { scheduleId: "nightly", name: "Nightly", provider: "codex", sinceMs: 1 };
			act(() => useFailedStarts.getState().questionsChanged(new Map([["run", waiting]])));
			expect(
				screen.getByRole("button", {
					name: `${t("automations.title")} · ${t("spaces.rail.needsAttention", { n: 1 })}`,
				}),
			).toBeTruthy();
			act(() => useFailedStarts.getState().questionsChanged(new Map()));
		});

		it("asks again for a first schedule each time the window comes back", async () => {
			render(<ActivityRail onOpenSettings={vi.fn()} />);
			await waitFor(() => expect(backend.listSchedules).toHaveBeenCalledTimes(1));
			expect(screen.queryByRole("button", { name: t("automations.title") })).toBeNull();
			backend.schedules = [{ id: "made-by-an-agent" }];
			act(() => {
				window.dispatchEvent(new Event("focus"));
			});
			expect(
				await screen.findByRole("button", { name: t("automations.title") }),
			).toBeTruthy();
			// Kept now, so the rail stops asking.
			act(() => {
				window.dispatchEvent(new Event("focus"));
			});
			expect(backend.listSchedules).toHaveBeenCalledTimes(2);
		});

		it("offers Automations nowhere in Basic, the default, and asks for no schedule", async () => {
			useStore.setState((state) => ({
				uiPrefs: { ...state.uiPrefs, interfaceMode: "basic" as const },
			}));
			backend.schedules = [{ id: "nightly" }];
			render(<ActivityRail onOpenSettings={vi.fn()} />);
			const listed = await openMore();
			expect(listed).not.toContain(t("automations.title"));
			expect(listed).toContain(t("common.session"));
			expect(screen.queryByRole("button", { name: t("automations.title") })).toBeNull();
			expect(backend.listSchedules).not.toHaveBeenCalled();
		});

		it("adds Plugins with the first plugin the person added that has a view", () => {
			const added = {
				...beadsContainer,
				plugin: { ...beadsContainer.plugin, distribution: "installed" },
			} as DurePluginViewContainer;
			const { rerender } = render(
				<ActivityRail onOpenSettings={vi.fn()} pluginContainers={[beadsContainer]} />,
			);
			expect(screen.queryByRole("button", { name: t("common.plugin") })).toBeNull();
			rerender(<ActivityRail onOpenSettings={vi.fn()} pluginContainers={[added]} />);
			expect(screen.getByRole("button", { name: t("common.plugin") })).toBeTruthy();
		});

		it("keeps an icon with something waiting on the rail though it was hidden", async () => {
			teamSpace.shown = true;
			try {
				useStore.setState((state) => ({
					uiPrefs: { ...state.uiPrefs, railViews: { channels: "hidden" } },
				}));
				useTeamUnread.setState({ channels: 0, agents: 0, unreadFrom: [] });
				render(<ActivityRail onOpenSettings={vi.fn()} />);
				expect(screen.queryByRole("button", { name: t("team.title") })).toBeNull();
				act(() => useTeamUnread.setState({ channels: 2 }));
				const channels = screen.getByRole("button", {
					name: `${t("team.title")} · ${t("team.rail.unread", { count: 2 })}`,
				});
				fireEvent.contextMenu(channels);
				expect(
					await screen.findByRole("menuitem", {
						name: t("sidebar.rail.hideWhenNothingWaits"),
					}),
				).toBeTruthy();
			} finally {
				teamSpace.shown = false;
				useTeamUnread.setState({ channels: 0, agents: 0, unreadFrom: [] });
			}
		});

		it("puts the chip on More while the open view is off the rail", () => {
			useWindowSidebarStore.setState({ open: true, tab: "recovery" });
			render(<ActivityRail onOpenSettings={vi.fn()} />);
			const more = screen.getByRole("button", { name: t("sidebar.rail.more") });
			const spaces = screen.getByRole("button", { name: t("common.space") });
			// The chip is the selected surface, so More now wears what Spaces,
			// unselected, does not.
			expect(more.className).not.toBe(spaces.className);
			act(() => useWindowSidebarStore.getState().setTab("files"));
			expect(more.className).toBe(spaces.className);
		});
	});
});
