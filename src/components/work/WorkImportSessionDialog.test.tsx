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

const mocks = vi.hoisted(() => ({
	listProviderConversations: vi.fn(),
	loadProviderConversationDetails: vi.fn(),
	launchLocal: vi.fn(),
	launchRemote: vi.fn(),
	message: vi.fn(),
	census: vi.fn(),
}));

vi.mock("@tauri-apps/plugin-dialog", () => ({ message: mocks.message }));
vi.mock("@/lib/agents/providerConversationDiscovery", () => ({
	listProviderConversations: mocks.listProviderConversations,
	loadProviderConversationDetails: mocks.loadProviderConversationDetails,
}));
vi.mock("@/lib/sessions/launch/discoveredConversationLaunch", () => ({
	launchDiscoveredLocalConversationPane: mocks.launchLocal,
	launchDiscoveredRemoteConversationPane: mocks.launchRemote,
}));
vi.mock("@/lib/hmux/identity/hmuxControlPlaneCensusObservation", () => ({
	requestHmuxControlPlaneCensus: mocks.census,
}));

import {
	WorkImportSessionDialog,
	WorkImportSessionDialogHost,
} from "@/components/work/WorkImportSessionDialog";
import { setLang, t } from "@/lib/i18n";
import { resetRecentSessionHistoryForTests } from "@/lib/sessions/recentSessionHistoryResource";
import { DEFAULT_SESSIONS_VIEW_OPTIONS } from "@/lib/sessions/sessionsViewOptions";
import { useWorkImportSessionStore } from "@/lib/work/workImportSessionStore";
import { useStore } from "@/store";

const initialStore = useStore.getState();

beforeEach(() => {
	resetRecentSessionHistoryForTests();
	setLang("en");
	useWorkImportSessionStore.setState({ open: false, initialQuery: "", nonce: 0 });
	useStore.setState(
		{
			...initialStore,
			projects: [],
			agents: [],
			agentActivity: {},
			layouts: {},
			spaces: [{ id: "desktop-active", name: "Product" }],
			activeSpaceId: "desktop-active",
			sshHosts: [
				{
					id: "build-mac",
					name: "Build Mac",
					host: "build.test",
					port: 22,
					user: "agent",
					auth: "auto",
				},
			],
			uiPrefs: {
				...initialStore.uiPrefs,
				sessionsViewOptions: DEFAULT_SESSIONS_VIEW_OPTIONS,
			},
		},
		true,
	);
	mocks.listProviderConversations.mockResolvedValue([
		{
			provider: "codex",
			id: "local-conv-1",
			title: "Fix queue retry",
			mtime: Date.now() / 1000,
			cwd: "/repo/app",
			repositoryRoot: "/repo/app",
			resumeCapability: "exact",
			executionLocation: "local",
			workingDirectoryAvailable: true,
		},
	]);
	mocks.loadProviderConversationDetails.mockResolvedValue({
		subagents: [],
		totalCount: 0,
	});
	mocks.launchLocal.mockResolvedValue({
		id: "agent-local-1",
		name: "codex-resume",
		provider: "codex",
		projectId: "proj-1",
		worktreePath: "/repo/app",
		branch: "",
		sessionId: "sess-1",
		sessionKind: "pty",
		conversationId: "local-conv-1",
	});
	mocks.launchRemote.mockResolvedValue({ id: "agent-remote-1" });
	mocks.census.mockRejectedValue(
		new Error("hmux_discovery_census_worker_failed"),
	);
});

afterEach(() => {
	cleanup();
	vi.clearAllMocks();
	useWorkImportSessionStore.setState({ open: false, initialQuery: "", nonce: 0 });
	useStore.setState(initialStore, true);
});

describe("WorkImportSessionDialog (#4620)", () => {
	it("does not query provider history while closed", () => {
		render(<WorkImportSessionDialog open={false} onOpenChange={vi.fn()} />);

		expect(screen.queryByRole("dialog")).toBeNull();
		expect(mocks.listProviderConversations).not.toHaveBeenCalled();
	});

	it("searches, refreshes, and closes cleanly when resuming a local past CLI session", async () => {
		const onOpenChange = vi.fn();
		render(<WorkImportSessionDialog open onOpenChange={onOpenChange} />);

		expect(
			await screen.findByRole("dialog", {
				name: t("work.importSession.title"),
			}),
		).toBeTruthy();
		await screen.findByRole("article", { name: /Fix queue retry/ });

		const search = screen.getByRole("textbox");
		fireEvent.change(search, { target: { value: "no-match" } });
		await waitFor(() =>
			expect(screen.queryByRole("article", { name: /Fix queue retry/ })).toBeNull(),
		);
		fireEvent.change(search, { target: { value: "Fix" } });
		await screen.findByRole("article", { name: /Fix queue retry/ });

		const readsBefore = mocks.listProviderConversations.mock.calls.length;
		fireEvent.click(screen.getByRole("button", { name: t("common.refresh") }));
		await waitFor(() =>
			expect(mocks.listProviderConversations.mock.calls.length).toBeGreaterThan(
				readsBefore,
			),
		);

		fireEvent.click(
			screen.getByRole("button", { name: /Details.*Fix queue retry/i }),
		);
		fireEvent.click(
			await screen.findByRole("button", {
				name: /Continue in a new pane.*Fix queue retry/i,
			}),
		);

		await waitFor(() =>
			expect(mocks.launchLocal).toHaveBeenCalledWith(
				expect.objectContaining({
					provider: "codex",
					conversationId: "local-conv-1",
					cwd: "/repo/app",
					workspaceRoot: "/repo/app",
					desktopId: "desktop-active",
				}),
			),
		);
		await waitFor(() => expect(onOpenChange).toHaveBeenCalledWith(false));
	});

	it("keeps the dialog open when resuming a session fails", async () => {
		mocks.launchLocal.mockRejectedValueOnce(new Error("launch_boom"));
		const onOpenChange = vi.fn();
		render(<WorkImportSessionDialog open onOpenChange={onOpenChange} />);

		await screen.findByRole("article", { name: /Fix queue retry/ });
		fireEvent.click(
			screen.getByRole("button", { name: /Details.*Fix queue retry/i }),
		);
		fireEvent.click(
			await screen.findByRole("button", {
				name: /Continue in a new pane.*Fix queue retry/i,
			}),
		);

		await waitFor(() => expect(mocks.message).toHaveBeenCalledOnce());
		expect(onOpenChange).not.toHaveBeenCalledWith(false);
	});

	it("handles unregistered SSH session confirmation and closes both dialogs after remote resume", async () => {
		mocks.listProviderConversations.mockResolvedValue([
			{
				provider: "codex",
				id: "remote-conv-1",
				title: "Continue remote rollout",
				mtime: Date.now() / 1000,
				cwd: "/srv/product/.worktrees/rollout",
				repositoryRoot: "/srv/product",
				resumeCapability: "exact",
				executionLocation: "ssh",
				hostId: "build-mac",
				workingDirectoryAvailable: true,
			},
		]);
		const onOpenChange = vi.fn();
		render(<WorkImportSessionDialog open onOpenChange={onOpenChange} />);

		fireEvent.click(
			await screen.findByRole("button", {
				name: /Details.*Continue remote rollout/i,
			}),
		);
		fireEvent.click(
			await screen.findByRole("button", {
				name: /Review SSH setup.*Continue remote rollout/i,
			}),
		);

		const confirmDialog = await screen.findByRole("dialog", {
			name: t("sessions.remoteResume.title"),
		});
		expect(confirmDialog.textContent).toContain("Build Mac");
		expect(confirmDialog.textContent).toContain("agent@build.test");
		expect(confirmDialog.textContent).toContain("/srv/product");
		expect(confirmDialog.textContent).toContain("new pane");
		expect(mocks.message).not.toHaveBeenCalled();

		// Canceling the SSH confirmation keeps the importer dialog open.
		fireEvent.click(screen.getByRole("button", { name: t("common.cancel") }));
		await waitFor(() =>
			expect(
				screen.queryByRole("dialog", {
					name: t("sessions.remoteResume.title"),
				}),
			).toBeNull(),
		);
		expect(onOpenChange).not.toHaveBeenCalledWith(false);
		expect(mocks.launchRemote).not.toHaveBeenCalled();
		expect(useStore.getState().projects).toEqual([]);
		expect(useStore.getState().agents).toEqual([]);

		// Confirming launches the remote session and closes the importer dialog.
		fireEvent.click(
			await screen.findByRole("button", {
				name: /Review SSH setup.*Continue remote rollout/i,
			}),
		);
		await screen.findByRole("dialog", {
			name: t("sessions.remoteResume.title"),
		});
		fireEvent.click(
			screen.getByRole("button", {
				name: t("sessions.remoteResume.confirmAction"),
			}),
		);

		await waitFor(() =>
			expect(mocks.launchRemote).toHaveBeenCalledWith({
				provider: "codex",
				conversationId: "remote-conv-1",
				cwd: "/srv/product/.worktrees/rollout",
				workspaceRoot: "/srv/product",
				hostId: "build-mac",
				desktopId: "desktop-active",
			}),
		);
		await waitFor(() => expect(onOpenChange).toHaveBeenCalledWith(false));
	});

	it("pre-filters to a held conversation ID and clears restrictive pane filters via the store host", async () => {
		const now = Date.now() / 1000;
		mocks.listProviderConversations.mockResolvedValue([
			{
				provider: "claude",
				id: "conv-other-111",
				title: "Unrelated local session",
				mtime: now,
				cwd: "/repo-a",
				repositoryRoot: "/repo-a",
				resumeCapability: "exact",
				executionLocation: "local",
				workingDirectoryAvailable: true,
			},
			{
				provider: "claude",
				id: "conv-held-999",
				title: "Held elsewhere session",
				mtime: now - 5,
				cwd: "/repo-b",
				repositoryRoot: "/repo-b",
				resumeCapability: "exact",
				executionLocation: "local",
				workingDirectoryAvailable: true,
			},
		]);
		useStore.getState().setUiPrefs({
			sessionsViewOptions: {
				...DEFAULT_SESSIONS_VIEW_OPTIONS,
				paneFilter: "open_only",
			},
		});

		render(<WorkImportSessionDialogHost />);
		expect(screen.queryByRole("dialog")).toBeNull();

		act(() =>
			useWorkImportSessionStore
				.getState()
				.openDialog({ query: "conv-held-999" }),
		);

		expect(
			await screen.findByRole("article", { name: /Held elsewhere session/ }),
		).toBeTruthy();
		expect(
			screen.queryByRole("article", { name: /Unrelated local session/ }),
		).toBeNull();
		expect(useStore.getState().uiPrefs.sessionsViewOptions.paneFilter).toBe(
			"all",
		);
	});

	it("keeps a failed remote SSH session launch retryable in the confirmation dialog", async () => {
		mocks.listProviderConversations.mockResolvedValue([
			{
				provider: "codex",
				id: "remote-conv-retry",
				title: "Retry remote rollout",
				mtime: Date.now() / 1000,
				cwd: "/srv/product/.worktrees/rollout",
				repositoryRoot: "/srv/product",
				resumeCapability: "exact",
				executionLocation: "ssh",
				hostId: "build-mac",
				workingDirectoryAvailable: true,
			},
		]);
		mocks.launchRemote.mockRejectedValueOnce(
			new Error("remote_transport_failed"),
		);
		const onOpenChange = vi.fn();
		render(<WorkImportSessionDialog open onOpenChange={onOpenChange} />);

		fireEvent.click(
			await screen.findByRole("button", {
				name: /Details.*Retry remote rollout/i,
			}),
		);
		fireEvent.click(
			await screen.findByRole("button", {
				name: /Review SSH setup.*Retry remote rollout/i,
			}),
		);
		await screen.findByRole("dialog", {
			name: t("sessions.remoteResume.title"),
		});
		fireEvent.click(
			screen.getByRole("button", {
				name: t("sessions.remoteResume.confirmAction"),
			}),
		);

		const alert = await screen.findByRole("alert");
		expect(alert.textContent).toContain("remote_transport_failed");
		expect(alert.textContent).toContain("No pane was opened");
		expect(
			screen
				.getByRole("button", {
					name: t("sessions.remoteResume.confirmAction"),
				})
				.hasAttribute("disabled"),
		).toBe(false);
		expect(onOpenChange).not.toHaveBeenCalledWith(false);
	});

	it("filters out sessions open in exact panes and supports bulk collapse/expand without census", async () => {
		const now = Date.now() / 1000;
		useStore.setState({
			projects: [
				{
					id: "project-open",
					name: "repo-a",
					path: "/repo-a",
					kind: "local" as const,
					isRepo: true,
				},
			],
			agents: [
				{
					id: "agent-open",
					name: "open-agent",
					provider: "claude" as const,
					projectId: "project-open",
					worktreePath: "/repo-a",
					branch: "main",
					sessionId: "runtime-open",
					sessionKind: "pty" as const,
					conversationId: "conversation-open",
				},
			],
			agentActivity: { "agent-open": "exited" },
			layouts: {
				"desktop-active": {
					panels: {
						"agent:agent-open": {
							contentComponent: "agent",
							params: { agentRef: { agentId: "agent-open" } },
						},
					},
				},
			},
		});
		mocks.listProviderConversations.mockResolvedValue([
			{
				provider: "claude",
				id: "conversation-open",
				title: "Alpha open pane",
				mtime: now,
				cwd: "/repo-a",
				repositoryRoot: "/repo-a",
				resumeCapability: "exact",
				executionLocation: "local",
				workingDirectoryAvailable: true,
			},
			{
				provider: "codex",
				id: "conversation-closed",
				title: "Zulu closed pane",
				mtime: now - 1,
				cwd: "/repo-b",
				repositoryRoot: "/repo-b",
				resumeCapability: "exact",
				executionLocation: "local",
				workingDirectoryAvailable: true,
			},
		]);

		render(<WorkImportSessionDialog open onOpenChange={vi.fn()} />);
		await screen.findByRole("article", { name: /Alpha open pane/ });
		expect(mocks.census).not.toHaveBeenCalled();

		fireEvent.pointerDown(
			screen.getByRole("button", { name: "Session view options" }),
			{ button: 0, ctrlKey: false },
		);
		fireEvent.click(screen.getByRole("menuitem", { name: "Collapse all" }));
		await waitFor(() =>
			expect(screen.queryByRole("article", { name: /Alpha open pane/ })).toBeNull(),
		);

		fireEvent.pointerDown(
			screen.getByRole("button", { name: "Session view options" }),
			{ button: 0, ctrlKey: false },
		);
		fireEvent.click(screen.getByRole("menuitem", { name: "Expand all" }));
		expect(await screen.findByRole("article", { name: /Alpha open pane/ })).toBeTruthy();

		fireEvent.pointerDown(
			screen.getByRole("button", { name: "Session view options" }),
			{ button: 0, ctrlKey: false },
		);
		fireEvent.pointerMove(screen.getByRole("menuitem", { name: "Filter" }), {
			pointerType: "mouse",
		});
		fireEvent.click(
			await screen.findByRole("menuitemradio", {
				name: "Exclude sessions open in panes",
			}),
		);

		expect(await screen.findByRole("article", { name: /Zulu closed pane/ })).toBeTruthy();
		expect(screen.queryByRole("article", { name: /Alpha open pane/ })).toBeNull();
		expect(useStore.getState().uiPrefs.sessionsViewOptions.paneFilter).toBe(
			"exclude_open",
		);
		expect(mocks.census).not.toHaveBeenCalled();
	});
});
