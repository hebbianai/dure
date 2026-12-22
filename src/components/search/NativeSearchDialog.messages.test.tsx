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
	searchDureAgentConversations: vi.fn(),
	listDureBackendProfilesIfAny: vi.fn(),
	revealAgent: vi.fn(),
	runShell: vi.fn(),
}));

vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
	writeText: vi.fn(),
}));
vi.mock("@/lib/workspace/dock/openScmPanel", () => ({
	openGitPanel: vi.fn(),
}));
vi.mock("@/lib/workspace/dock", () => ({
	openAgentPanelOnDesktop: vi.fn(),
	withDesktopDockview: vi.fn(),
}));
vi.mock("@/lib/workspace/dock/terminalOpen", () => ({
	openTerminal: vi.fn(),
}));
vi.mock("@/lib/workspace/dock/dockRegistry", async (importOriginal) => ({
	...(await importOriginal<
		typeof import("@/lib/workspace/dock/dockRegistry")
	>()),
	mountedDockviewEntries: () => [],
}));
vi.mock("@/lib/workspace/dock/panelFocusHandoff", async (importOriginal) => ({
	...(await importOriginal<
		typeof import("@/lib/workspace/dock/panelFocusHandoff")
	>()),
	navigateToPanel: vi.fn(),
}));
vi.mock("@/lib/files/fileViewerPane", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/files/fileViewerPane")>()),
	openFileViewer: vi.fn(),
}));
vi.mock("@/lib/ipc/process", () => ({
	runShell: mocks.runShell,
}));
vi.mock("@/lib/ipc", () => ({
	hostToOpts: vi.fn(),
	sshExecOnce: vi.fn(),
}));
vi.mock("@/lib/ipc/dureAgentConversationSearch", () => ({
	searchDureAgentConversations: mocks.searchDureAgentConversations,
}));
vi.mock("@/lib/ipc/dureBackendProfiles", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc/dureBackendProfiles")>()),
	listDureBackendProfilesIfAny: mocks.listDureBackendProfilesIfAny,
}));
vi.mock("@/lib/agents/nextUpNavigation", async (importOriginal) => ({
	...(await importOriginal<
		typeof import("@/lib/agents/nextUpNavigation")
	>()),
	revealAgent: mocks.revealAgent,
}));
vi.mock("@/components/plugins/usePluginViewCatalog", () => ({
	usePluginViewCatalog: () => ({ containers: [] }),
}));
vi.mock("@/lib/plugins/usePluginPermissionWorkspace", () => ({
	usePluginsEnabled: () => new Set<string>(),
}));

import { NativeSearchDialog } from "@/components/search/NativeSearchDialog";
import { useChatMessageJumpStore } from "@/lib/agents/chat/chatMessageJumpStore";
import { t } from "@/lib/i18n";
import { useChatMessageSearchStore } from "@/lib/search/chatMessageSearchStore";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";

const initialStore = useStore.getState();

function seedAgents() {
	const first = agentFixture({
		id: "agent-dup-1111",
		name: "rev-1",
		displayName: "Reviewer",
		provider: "claude",
		projectId: "proj-1",
		worktreePath: "/repos/dure/.worktrees/rev-1",
		branch: "fix/db",
		interactionProfile: {
			schemaVersion: 1,
			kind: "structured_protocol",
			backendProfileId: "local",
			interactionSessionId: "session-dup-1",
		},
		executionProfile: {
			kind: "credential_reference",
			reference_id: "acc-work",
			credential_generation: null,
		},
	});
	const second = agentFixture({
		id: "agent-dup-2222",
		name: "rev-2",
		displayName: "Reviewer",
		provider: "claude",
		projectId: "proj-1",
		worktreePath: "/repos/dure/.worktrees/rev-2",
		branch: "feat/ui",
		interactionProfile: {
			schemaVersion: 1,
			kind: "structured_protocol",
			backendProfileId: "local",
			interactionSessionId: "session-dup-2",
		},
		executionProfile: {
			kind: "credential_reference",
			reference_id: "acc-work",
			credential_generation: null,
		},
	});
	const remote = agentFixture({
		id: "agent-remote",
		name: "Deployer",
		displayName: "Deployer",
		provider: "claude",
		projectId: "proj-remote",
		worktreePath: "/srv/api",
		branch: "main",
		interactionProfile: {
			schemaVersion: 1,
			kind: "structured_protocol",
			backendProfileId: "backend-build",
			interactionSessionId: "session-remote",
		},
	});
	useStore.setState({
		activeSpaceId: "desk-1",
		spaces: [{ id: "desk-1", name: "Main" }],
		layouts: {},
		projects: [
			{ id: "proj-1", name: "dure", path: "/repos/dure", kind: "local", isRepo: true },
			{
				id: "proj-remote",
				name: "api",
				path: "/srv/api",
				kind: "ssh",
				sshHostId: "host-build",
				isRepo: true,
			},
		],
		sshHosts: [
			{
				id: "host-build",
				name: "Build box",
				host: "build.example.com",
				port: 22,
				user: "dev",
				auth: "key",
			},
		],
		accounts: [
			{ id: "acc-work", provider: "claude", name: "Work", dir: "/tmp/work" },
			{ id: "acc-personal", provider: "claude", name: "Personal", dir: "/tmp/personal" },
		],
		activeAccounts: { claude: "acc-work" },
		agents: [first, second, remote],
		agentActivity: { "agent-dup-1111": "exited", "agent-dup-2222": "waiting" },
	});
}

describe("NativeSearchDialog retained Chat message search", () => {
	beforeEach(() => {
		vi.clearAllMocks();
		mocks.runShell.mockResolvedValue({ stdout: "", stderr: "", code: 0 });
		mocks.listDureBackendProfilesIfAny.mockResolvedValue([
			{
				id: "backend-build",
				default: false,
				kind: "ssh",
				target: {
					source: "ssh",
					hostId: "backend-build",
					appHostId: "host-build",
					remote: {
						host: "build.example.com",
						port: 22,
						user: "dev",
					},
				},
				missingCapabilities: [],
				protocolSupported: true,
			},
		]);
		useChatMessageSearchStore.getState().clear();
		useChatMessageJumpStore.setState({ jump: null, returnBanner: null });
		seedAgents();
	});

	afterEach(() => {
		cleanup();
		useStore.setState(initialStore, true);
		useChatMessageSearchStore.getState().clear();
		useChatMessageJumpStore.setState({ jump: null, returnBanner: null });
	});

	it("shows passages with disambiguated same-name agents, reports unreachable computers, jumps in place, and preserves query and selection when going back", async () => {
		mocks.searchDureAgentConversations.mockImplementation(
			async (profileId: string) => {
				if (profileId === "backend-build") {
					return { kind: "unreachable", message: "timed out" };
				}
				return {
					kind: "ok",
					result: {
						hits: [
							{
								interactionSessionId: "session-dup-2",
								agentId: "agent-dup-2222",
								providerId: "claude",
								timelineEpoch: "timeline-1",
								sequence: 20,
								itemId: "msg-20",
								role: "user",
								excerpt: "Did we see ECONNREFUSED again?",
								exactPhrase: true,
								createdAtMs: 1_700_000_200_000,
							},
							{
								interactionSessionId: "session-dup-1",
								agentId: "agent-dup-1111",
								providerId: "claude",
								timelineEpoch: "timeline-1",
								sequence: 4,
								itemId: "msg-4",
								role: "assistant",
								excerpt: "Yesterday's ECONNREFUSED came from port 5432.",
								exactPhrase: true,
								createdAtMs: 1_700_000_100_000,
							},
						],
						truncated: false,
						incompleteSessionIds: [],
						unsearchedSessionIds: [],
					},
				};
			},
		);

		const view = render(
			<NativeSearchDialog request={{ revision: 1, initialQuery: "" }} />,
		);
		const input = await screen.findByRole("combobox");
		fireEvent.change(input, { target: { value: "? ECONNREFUSED" } });

		await waitFor(() =>
			expect(screen.getAllByRole("option")).toHaveLength(2),
		);

		// Two agents with the same name ("Reviewer") remain distinguishable via branch.
		const disambiguators = Array.from(
			document.querySelectorAll('[data-slot="message-agent-disambiguator"]'),
			(el) => el.textContent,
		);
		expect(disambiguators).toEqual(["feat/ui", "fix/db"]);

		// Unreachable remote computer is reported clearly.
		const banner = document.querySelector(
			'[data-slot="chat-message-unsearched-banner"]',
		);
		expect(banner?.textContent).toContain("Build box");

		// Select the SECOND hit (the older reply in the ended conversation).
		fireEvent.keyDown(input, { key: "ArrowDown" });
		fireEvent.keyDown(input, { key: "Enter" });

		expect(mocks.revealAgent).toHaveBeenCalledWith("agent-dup-1111");
		expect(useChatMessageJumpStore.getState().jump).toMatchObject({
			backendProfileId: "local",
			agentId: "agent-dup-1111",
			interactionSessionId: "session-dup-1",
			sequence: 4,
			itemId: "msg-4",
		});

		// Going back preserves the exact query AND the second hit as selected.
		view.rerender(
			<NativeSearchDialog
				request={{ revision: 2, initialQuery: "", restoreMessageSearch: true }}
			/>,
		);
		const restoredInput = await screen.findByRole<HTMLInputElement>("combobox");
		expect(restoredInput.value).toBe("? ECONNREFUSED");
		await waitFor(() => {
			const options = screen.getAllByRole("option");
			expect(options).toHaveLength(2);
			expect(options[1]?.getAttribute("aria-selected")).toBe("true");
		});
	});

	it("keeps results from a previous account out of the next account's view", async () => {
		let resolvePrevious!: (value: unknown) => void;
		mocks.searchDureAgentConversations.mockImplementationOnce(
			() =>
				new Promise((resolve) => {
					resolvePrevious = resolve;
				}),
		);
		mocks.searchDureAgentConversations.mockResolvedValue({
			kind: "ok",
			result: {
				hits: [],
				truncated: false,
				incompleteSessionIds: [],
				unsearchedSessionIds: [],
			},
		});

		const view = render(
			<NativeSearchDialog request={{ revision: 1, initialQuery: "" }} />,
		);
		const input = await screen.findByRole("combobox");
		fireEvent.change(input, { target: { value: "? secret phrase" } });

		await waitFor(() =>
			expect(mocks.searchDureAgentConversations).toHaveBeenCalled(),
		);

		// Switch active account before the previous account's response arrives.
		act(() => {
			useStore.setState({
				activeAccounts: { claude: "acc-personal" },
			});
		});

		// Resolve the late answer from the previous account: it must be ignored.
		await act(async () => {
			resolvePrevious({
				kind: "ok",
				result: {
					hits: [
						{
							interactionSessionId: "session-dup-1",
							agentId: "agent-dup-1111",
							providerId: "claude",
							timelineEpoch: "timeline-1",
							sequence: 4,
							itemId: "msg-4",
							role: "assistant",
							excerpt: "Previous account secret phrase",
							exactPhrase: true,
							createdAtMs: 1_700_000_100_000,
						},
					],
					truncated: false,
					incompleteSessionIds: [],
					unsearchedSessionIds: [],
				},
			});
		});

		expect(screen.queryByText(/Previous account secret phrase/)).toBeNull();
		expect(useChatMessageSearchStore.getState().saved).toBeNull();

		// Reopening search under the next account starts clean with no saved state.
		view.rerender(
			<NativeSearchDialog
				request={{ revision: 2, initialQuery: "", restoreMessageSearch: true }}
			/>,
		);
		const nextInput = await screen.findByRole<HTMLInputElement>("combobox");
		expect(nextInput.value).toBe("");
		expect(screen.queryByText(t("search.results.empty"))).toBeNull();
	});
});
