// @vitest-environment jsdom
import { act, cleanup, render, renderHook } from "@testing-library/react";
import { LazyQuickDispatchOverlay } from "@/components/agents/quickDispatch/LazyQuickDispatchOverlay";
import { WorktreeAgentDialog } from "@/components/agents/WorktreeAgentDialog";
import { requestQuickDispatch } from "@/lib/agents/quickDispatch/quickDispatchActivation";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useWorkNew } from "@/components/work/useWorkNew";
import { useComposerDrafts } from "@/lib/team/composerDrafts";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { setDesktopPlatform } from "@/test/desktopPlatform";
import { useStore } from "@/store";
import { agentFixture } from "@/test/agentFixtures";

vi.mock("./useCloudEnvironments", () => ({
	useCloudEnvironments: () => ({
		scope: "none",
		loading: false,
		choices: { catalog: undefined },
	}),
}));
vi.mock("@/components/usage/useAccountUsageReport", () => ({
	useAccountUsageReport: () => null,
}));
vi.mock("@/components/agents/useProjectRepository", () => ({
	useProjectRepository: () => ({ state: undefined }),
}));
vi.mock("@/components/agents/addAgent/useHostBackend", () => ({
	useHostBackend: () => ({
		known: false,
		runs: false,
		profileId: undefined,
		retry: vi.fn(),
	}),
}));
vi.mock("@/lib/agents/backendLoginRegistry", () => ({
	useBackendLogins: () => ({
		registry: undefined,
		loading: false,
		observing: false,
		failed: false,
		retry: vi.fn(),
	}),
}));
vi.mock("@/components/agents/useProviderCatalog", () => ({
	useProviderCatalog: () => ({
		catalog: undefined,
		loading: false,
		error: undefined,
		onOpenChange: vi.fn(),
	}),
}));
vi.mock("./useWorkConversations", () => ({
	useWorkConversations: () => ({ rows: [], selected: undefined }),
}));

const place = vi.hoisted(() => ({ choice: vi.fn(async (_place: unknown): Promise<unknown> => undefined) }));
vi.mock("@/lib/work/cloudPlace", async (original) => ({
	...(await original<typeof import("@/lib/work/cloudPlace")>()),
	readCloudChoice: place.choice,
}));

beforeEach(() => {
	place.choice.mockReset().mockResolvedValue(undefined);
	useComposerDrafts.setState({ drafts: new Map() });
	useWorkNewStore.setState({
		open: false,
		focusRequest: 0,
		attempt: null,
		started: null,
		folderWaits: false,
		providerChosen: false,
		choices: null,
	});
	useStore.setState({
		agents: [],
		projects: [],
		accounts: [],
		sshHosts: [],
		activeAccounts: {},
		installedAgents: [],
		installedAgentsDetected: false,
		uiPrefs: {
			...useStore.getState().uiPrefs,
			defaultProvider: undefined,
			interfaceMode: "pro",
		},
	});
});
afterEach(cleanup);

it("opens the same Work draft from a Space request and a repository's provider options", () => {
	useWindowSidebarStore.getState().setTab("spaces");
	render(<LazyQuickDispatchOverlay />);
	act(() => requestQuickDispatch());
	expect(useWindowSidebarStore.getState().tab).toBe("work");
	expect(useWorkNewStore.getState().open).toBe(true);
	act(() => {
		useWorkNewStore.getState().close();
		useWindowSidebarStore.getState().setTab("spaces");
	});
	render(<WorktreeAgentDialog desktopId="desk" host={{ id: "ssh", name: "Server" }}
		initialPath="/repo" initialProvider="kimi" onClose={vi.fn()} />);
	expect(useWindowSidebarStore.getState().tab).toBe("work");
	expect(useWorkNewStore.getState()).toMatchObject({
		open: true, choices: { provider: "kimi", hostId: "ssh", folderPath: "/repo" },
	});
});

describe("useWorkNew Auto provider selection (N4)", () => {
	it("prefers the first installed provider in Auto mode", () => {
		useStore.getState().setInstalledAgents(["codex"]);
		const { result } = renderHook(() => useWorkNew(false));
		expect(result.current.initial.provider).toBe("codex");
		expect(result.current.installed).toEqual(["codex"]);
		expect(result.current.installedDetected).toBe(true);
	});

	it("passes over Codex on a Windows computer, where it can't run yet (#1954)", () => {
		setDesktopPlatform("windows");
		useStore.getState().setInstalledAgents(["codex"]);
		const { result } = renderHook(() => useWorkNew(false));
		expect(result.current.initial.provider).toBe("claude");
	});

	it("updates Auto provider when local detection resolves after Work + New opens", () => {
		const { result } = renderHook(() => useWorkNew(false));
		act(() => result.current.show());
		expect(result.current.choices.provider).toBe("claude");

		act(() => useStore.getState().setInstalledAgents(["codex"]));
		expect(result.current.choices.provider).toBe("codex");
	});

	it("preserves an explicit user provider choice when detection resolves later", () => {
		const { result } = renderHook(() => useWorkNew(false));
		act(() => result.current.show());
		act(() => result.current.change({ provider: "kimi" }));
		expect(result.current.choices.provider).toBe("kimi");

		act(() => useStore.getState().setInstalledAgents(["codex"]));
		expect(result.current.choices.provider).toBe("kimi");
	});
});

describe("useWorkNew first local Claude Chat download notice (N1)", () => {
	it("sets firstLocalChatNoticeKey for the first local Claude Chat start and clears it once a local Claude chat agent exists", () => {
		useStore.setState({
			uiPrefs: {
				...useStore.getState().uiPrefs,
				defaultProvider: "claude",
				defaultAgentPane: "chat",
			},
		});
		const { result } = renderHook(() => useWorkNew(false));
		act(() => result.current.show());
		expect(result.current.firstLocalChatNoticeKey).toBe(
			"agents.quickDispatch.progress.firstClaudeChat",
		);

		act(() =>
			useStore.setState({
				agents: [
					agentFixture({
						id: "claude-chat-1",
						provider: "claude",
						interactionProfile: {
							schemaVersion: 1,
							kind: "structured_protocol",
							backendProfileId: "local",
							interactionSessionId: "s-1",
						},
					}),
				],
			}),
		);
		expect(result.current.firstLocalChatNoticeKey).toBeUndefined();
	});
});

describe("useWorkNew with a repository that uses the cloud when possible", () => {
	const projects = ["cedar", "grove"].map((id) => ({ id, name: id, path: `/work/${id}`, kind: "local" as const, isRepo: true }));
	async function openOn(projectId: string) {
		useStore.setState({ projects });
		useStore.getState().setInstalledAgents(["codex"]);
		place.choice.mockImplementation(async (at) =>
			(at as { path: string }).path === "/work/cedar"
				? { repository: "owner/cedar", clouds: ["codex"] }
				: { repository: "owner/grove", clouds: [] });
		const view = renderHook(() => useWorkNew());
		await act(async () => view.result.current.show());
		await act(async () => view.result.current.change({ projectId }));
		return view.result;
	}

	it("opens on it, and follows the project and the provider", async () => {
		const result = await openOn("cedar");
		expect(place.choice).toHaveBeenLastCalledWith({ kind: "folder", path: "/work/cedar" });
		expect(result.current.choices).toMatchObject({ cloudIfPossible: true, cloudSetFor: "owner/cedar" });
		await act(async () => result.current.change({ projectId: "grove" }));
		expect(result.current.choices.cloudIfPossible).toBeUndefined();
		await act(async () => result.current.change({ projectId: "cedar" }));
		expect(result.current.choices.cloudIfPossible).toBe(true);
		// The yes didn't name this provider's cloud.
		await act(async () => result.current.change({ provider: "claude" }));
		expect(result.current.choices.cloudIfPossible).toBeUndefined();
	});

	it("leaves a place that the person picked for this start", async () => {
		const result = await openOn("cedar");
		await act(async () => result.current.change({ cloud: undefined, cloudIfPossible: undefined, placeChosen: true }));
		expect(result.current.choices.cloudIfPossible).toBeUndefined();
		await act(async () => result.current.change({ cloudIfPossible: true, placeChosen: true }));
		expect(result.current.choices).toMatchObject({ cloudIfPossible: true });
		expect(result.current.choices.cloudSetFor).toBeUndefined();
	});

	it("reads a restored start's choice again, and drops a cloud pick with its provider", async () => {
		const result = await openOn("grove");
		await act(async () => result.current.change({ cloudIfPossible: true, cloudSetFor: "owner/cedar" }));
		await act(async () => useWorkNewStore.setState((state) => ({ choices: { ...state.choices!, cloudSetFor: "owner/cedar" } })));
		expect(result.current.choices.cloudIfPossible).toBeUndefined();
		await act(async () => result.current.change({ cloudIfPossible: true, placeChosen: true }));
		await act(async () => result.current.change({ provider: "claude" }));
		expect(result.current.choices).toMatchObject({ placeChosen: undefined, cloudIfPossible: undefined });
	});
});
