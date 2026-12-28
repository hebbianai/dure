// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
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

beforeEach(() => {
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
