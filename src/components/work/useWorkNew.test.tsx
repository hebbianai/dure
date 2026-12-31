// @vitest-environment jsdom
import { act, cleanup, render, renderHook } from "@testing-library/react";
import { LazyQuickDispatchOverlay } from "@/components/agents/quickDispatch/LazyQuickDispatchOverlay";
import { WorktreeAgentDialog } from "@/components/agents/WorktreeAgentDialog";
import { requestQuickDispatch } from "@/lib/agents/quickDispatch/quickDispatchActivation";
import { useWindowSidebarStore } from "@/lib/sidebar/windowSidebarStore";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useProviderCatalog } from "@/components/agents/useProviderCatalog";
import * as hostBackend from "@/components/agents/addAgent/useHostBackend";
import * as suggestions from "./useProviderSuggestion";
import { useWorkNew } from "@/components/work/useWorkNew";
import { useComposerDrafts } from "@/lib/team/composerDrafts";
import { useWorkNewStore } from "@/lib/work/workNewStore";
import { useStore } from "@/store";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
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
	useProviderCatalog: vi.fn(() => ({
		catalog: undefined,
		loading: false,
		error: undefined,
		onOpenChange: vi.fn(),
	})),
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
		},
	});
});
afterEach(() => {
	cleanup();
	vi.restoreAllMocks();
});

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
	it("withholds the old server profile during setup and asks only on the new route", () => {
		const host = { id: "studio", name: "Studio", host: "studio.test", user: "dev", port: 22, auth: "auto" } as const;
		const route = { known: true, runs: true, profileId: "previous", retry: vi.fn() };
		const backend = vi.spyOn(hostBackend, "useHostBackend").mockReturnValue({
			...route, row: { kind: "host", host, setup: { kind: "offer", profileId: "new" } },
		});
		const suggest = vi.spyOn(suggestions, "useProviderSuggestion").mockReturnValue({
			refreshPreview: vi.fn(), levels: false, queuedLevels: false, levelPick: undefined, route: undefined, supported: false, enabled: false, pending: false, missing: true, error: undefined, pick: undefined,
		});
		const { result, rerender } = renderHook(() => useWorkNew());
		act(() => result.current.show());
		act(() => result.current.change({ hostId: host.id, autoProvider: true }));
		expect(result.current.backendSetup?.host).toEqual(host);
		expect(suggest.mock.lastCall?.[1]).toBeUndefined();
		expect(useProviderCatalog).toHaveBeenLastCalledWith(undefined);
		backend.mockReturnValue({ ...route, profileId: "new" });
		rerender();
		expect(result.current.backendSetup).toBeUndefined();
		expect(suggest.mock.lastCall).toEqual([true, "new", expect.objectContaining({ hostId: host.id }), true, false, undefined]);
	});
	it("uses the same Terminal requirement for the suggestion and the start", () => {
		useStore.setState({ uiPrefs: { ...useStore.getState().uiPrefs, defaultAgentPane: "terminal" } });
		const suggest = vi.spyOn(suggestions, "useProviderSuggestion").mockReturnValue({
			refreshPreview: vi.fn(), levels: false, queuedLevels: false, levelPick: undefined, route: undefined, supported: true, enabled: true, pending: false, missing: false, error: undefined, pick: undefined,
		});
		const { result } = renderHook(() => useWorkNew());
		act(() => result.current.show());
		expect(suggest.mock.lastCall?.[2].interactionPreference).toBe("native_cli");
		expect(result.current.choices.interactionPreference).toBe("native_cli");
		act(() => useStore.setState({ uiPrefs: { ...useStore.getState().uiPrefs, defaultAgentPane: "chat" } }));
		expect(suggest.mock.lastCall?.[2].interactionPreference).toBeUndefined();
		expect(result.current.choices.interactionPreference).toBeUndefined();
	});
	it("pins an account and effort on one request without writing a revision into the draft or the next choice", () => {
		const executionProfile = { kind: "credential_reference", reference_id: "home", credential_generation: "one" } as const;
		const workLevel = { kind: "hard", providerId: "codex", executionProfile } as const;
		const route = testDureBackendRouteAuthority("desk", "first");
		const notice = { reason: "room", window: "weekly", leftPercent: 70,
			workLevel: { kind: "hard", levelRevision: 7, reason: "override", effort: "high" } } as const;
		const pick = { provider: "codex", profile: executionProfile, notice, levelRevision: 7, model: "first", effort: "high" } as const;
		const base = { refreshPreview: vi.fn(), levels: true, queuedLevels: false, supported: true, enabled: true,
			pending: false, missing: false, route, error: undefined };
		const preview = vi.spyOn(suggestions, "useProviderSuggestion").mockReturnValue({ ...base, levelPick: pick, pick });
		const { result, rerender } = renderHook(() => useWorkNew());
		act(() => result.current.show());
		act(() => result.current.change({ workLevel }));
		act(() => result.current.change({ effort: "high" }));
		expect(result.current.choices).toMatchObject({
			workLevel: { ...workLevel, levelRevision: 7 }, workLevelRoute: route, effort: "high", accountId: null,
		});
		expect(useWorkNewStore.getState().choices?.workLevel).toEqual(workLevel);
		expect(preview.mock.lastCall?.[2].workLevel).toEqual(workLevel);
		act(() => result.current.change({ provider: "codex", model: "second", effort: null }));
		expect(useWorkNewStore.getState().choices?.workLevel).toBeUndefined();
		act(() => result.current.change({ workLevel: { kind: "hard" } }));
		preview.mockReturnValue({ ...base, pending: true, pick: undefined, levelPick: undefined, route: undefined });
		rerender();
		expect(result.current.choices.workLevel).toEqual({ kind: "hard" });
		expect(result.current.choices.effort).toBeNull();
		expect(result.current.choices.workLevelRoute).toBeUndefined();
		act(() => result.current.close());
		act(() => result.current.show());
		expect(result.current.choices.workLevel).toBeUndefined();
		expect(result.current.choices.effort).toBeNull();
	});

	it("leaves a hidden kind when an account is chosen on an older server", () => {
		const { result } = renderHook(() => useWorkNew(false));
		act(() => result.current.show());
		act(() => result.current.change({ workLevel: { kind: "hard" } }));
		act(() => result.current.change({ hostId: "studio" }));
		expect(result.current.auto.levels).toBe(false);
		expect(result.current.choices.workLevel?.kind).toBe("hard");
		act(() => result.current.change({ accountId: "home", model: null, effort: null }));
		expect(useWorkNewStore.getState().choices).toMatchObject({
			hostId: "studio", autoProvider: false, workLevel: undefined, workLevelRoute: undefined,
			accountId: "home", accountChoice: "fixed", model: null, effort: null,
		});
	});

	it("resets a provider permission when switching to Auto but allows an explicit mode afterwards", () => {
		const { result } = renderHook(() => useWorkNew(false));
		act(() => result.current.show());
		act(() => result.current.change({ provider: "codex", permission: "bypass_approvals" }));
		act(() => result.current.change({ autoProvider: true }));
		expect(useWorkNewStore.getState().choices?.permission).toBe("require_approvals");
		act(() => result.current.change({ permission: "auto_edit" }));
		expect(useWorkNewStore.getState().choices?.permission).toBe("auto_edit");
	});

	it("shows the effective permission while a saved Auto start is pending", () => {
		const { result } = renderHook(() => useWorkNew(false));
		act(() => result.current.show());
		act(() => result.current.setAttempt({
			...result.current.choices, autoProvider: true, permission: "inherit", files: [], body: "draft", requestId: "key",
		}));
		expect(result.current.choices.permission).toBe("require_approvals");
	});

	it("keeps the app-selected account when leaving Auto for its original provider", () => {
		vi.spyOn(suggestions, "useProviderSuggestion").mockReturnValue({
			refreshPreview: vi.fn(), levels: false, queuedLevels: false, levelPick: undefined, route: undefined, supported: true, enabled: true, pending: false, missing: false, error: undefined, pick: undefined,
		});
		const { result } = renderHook(() => useWorkNew());
		act(() => result.current.show());
		const provider = result.current.initial.provider;
		act(() => result.current.change({ provider, accountId: null, permission: "require_approvals" }));
		expect(useWorkNewStore.getState().choices).toMatchObject({ provider, autoProvider: false, accountChoice: "app_selected" });
	});

	it("asks for models only after a pick and uses the login a manual model would start on", () => {
		const account = { provider: "codex" as const, id: "selected", name: "Example", dir: "/fixture/selected" };
		useStore.setState({ accounts: [account], activeAccounts: { codex: account.id } });
		const waiting = { refreshPreview: vi.fn(), levels: false, queuedLevels: false, levelPick: undefined, route: undefined, supported: true, enabled: true, pending: false, missing: false, error: new Error(), pick: undefined };
		const suggest = vi.spyOn(suggestions, "useProviderSuggestion").mockReturnValue(waiting);
		const { result, rerender } = renderHook(() => useWorkNew());
		act(() => result.current.show());
		expect(useProviderCatalog).toHaveBeenLastCalledWith(undefined);
		suggest.mockReturnValue({
			...waiting, error: undefined, pick: {
				provider: "codex", notice: { reason: "only_login" }, profile: { kind: "provider_default" },
			},
		});
		rerender();
		expect(useProviderCatalog).toHaveBeenLastCalledWith(expect.objectContaining({
			key: expect.stringContaining('"accountId":"selected"'),
		}));
		act(() => result.current.change({ model: "typed-model" }));
		expect(useWorkNewStore.getState().choices).toMatchObject({
			autoProvider: false, provider: "codex", model: "typed-model", accountId: "selected",
		});
	});

	it.each([{ cloudIfPossible: true as const }, { cloud: { kind: "cloud" as const } }])(
		"keeps the service named by a cloud choice and leaves Auto (%j)", (cloud) => {
			vi.spyOn(suggestions, "useProviderSuggestion").mockImplementation((_open, _profile, choice) => ({
				refreshPreview: vi.fn(), levels: false, queuedLevels: false, levelPick: undefined, route: undefined,
				supported: !choice.cloud && !choice.cloudIfPossible,
				enabled: !choice.cloud && !choice.cloudIfPossible,
				pending: false, missing: false, error: undefined,
				pick: choice.cloud || choice.cloudIfPossible ? undefined : {
					provider: "codex", notice: { reason: "only_login" }, profile: { kind: "provider_default" },
				},
			}));
			const { result } = renderHook(() => useWorkNew());
			act(() => result.current.show());
			act(() => result.current.change({ ...cloud, hostId: null }));
			expect(result.current.choices).toMatchObject({
				...cloud, provider: "codex", autoProvider: false, permission: "inherit",
			});
			expect(result.current.auto.enabled).toBe(false);
		},
	);

	it("prefers the first installed provider in Auto mode", () => {
		useStore.getState().setInstalledAgents(["codex"]);
		const { result } = renderHook(() => useWorkNew(false));
		expect(result.current.initial.provider).toBe("codex");
		expect(result.current.installed).toEqual(["codex"]);
		expect(result.current.installedDetected).toBe(true);
	});

	it("updates Auto provider when local detection resolves after Work + New opens", () => {
		const { result } = renderHook(() => useWorkNew(false));
		act(() => result.current.show());
		expect(result.current.choices.provider).toBe("claude");

		act(() => useStore.getState().setInstalledAgents(["codex"]));
		expect(result.current.choices.provider).toBe("codex");
	});

	it("leaves a manual model and approval choice intact when detection arrives late", () => {
		const { result } = renderHook(() => useWorkNew(false));
		act(() => result.current.show());
		act(() => result.current.change({ model: "specific", permission: "require_approvals" }));
		act(() => useStore.getState().setInstalledAgents(["codex"]));
		expect(result.current.choices).toMatchObject({
			provider: "claude", autoProvider: false, model: "specific", permission: "require_approvals",
		});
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
	it("does not promise a particular download before Auto resolves the start", () => {
		vi.spyOn(suggestions, "useProviderSuggestion").mockReturnValue({
			refreshPreview: vi.fn(), levels: false, queuedLevels: false, levelPick: undefined, route: undefined, supported: true, enabled: true, pending: false, missing: false, error: undefined,
			pick: { provider: "claude", notice: { reason: "only_login" }, profile: { kind: "provider_default" } },
		});
		const { result } = renderHook(() => useWorkNew());
		act(() => result.current.show());
		expect(result.current.choices.provider).toBe("claude");
		expect(result.current.firstLocalChatNoticeKey).toBeUndefined();
	});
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

	function suggestClaude() {
		return vi.spyOn(suggestions, "useProviderSuggestion").mockImplementation((open, _profile, choice, wantsAuto) => {
			const supported = open && !choice.cloud && !choice.cloudIfPossible;
			const enabled = supported && wantsAuto;
			return {
				refreshPreview: vi.fn(), levels: false, queuedLevels: false, levelPick: undefined, route: undefined, supported, enabled, pending: false, missing: false, error: undefined,
				pick: enabled ? {
					provider: "claude", notice: { reason: "only_login" }, profile: { kind: "provider_default" },
				} : undefined,
			};
		});
	}

	it("shows the saved service on an untouched draft and follows only the opened repository", async () => {
		const suggestion = suggestClaude();
		const result = await openOn("cedar");
		expect(result.current.choices).toMatchObject({
			provider: "codex", cloudIfPossible: true, cloudSetFor: "owner/cedar", autoProvider: false,
		});
		expect(suggestion.mock.lastCall?.[3]).toBe(false);
		await act(async () => result.current.change({ projectId: "grove" }));
		expect(result.current.choices).toMatchObject({ provider: "claude", autoProvider: true });
		expect(result.current.choices.cloudIfPossible).toBeUndefined();
		await act(async () => result.current.change({ projectId: "cedar" }));
		expect(result.current.choices).toMatchObject({ provider: "codex", cloudIfPossible: true, autoProvider: false });
	});

	it("keeps an explicit Auto pick on this computer, then pins its service for a manual cloud pick", async () => {
		suggestClaude();
		const result = await openOn("grove");
		await act(async () => result.current.change({ autoProvider: true }));
		await act(async () => result.current.change({ projectId: "cedar" }));
		expect(result.current.choices).toMatchObject({ provider: "claude", autoProvider: true, hostId: null });
		expect(result.current.choices.cloudIfPossible).toBeUndefined();
		expect(result.current.choices.cloudSetFor).toBeUndefined();
		await act(async () => result.current.change({ cloudIfPossible: true, hostId: null, placeChosen: true }));
		expect(result.current.choices).toMatchObject({ provider: "claude", autoProvider: false, cloudIfPossible: true });
		expect(result.current.choices.cloudSetFor).toBeUndefined();
	});

	it("does not suggest a service or send while an untouched repository choice is pending", async () => {
		const suggestion = suggestClaude();
		const result = await openOn("grove");
		let finish!: (choice: unknown) => void;
		place.choice.mockReturnValueOnce(new Promise((resolve) => { finish = resolve; }));
		await act(async () => result.current.change({ projectId: "cedar" }));
		expect(result.current.auto.pending).toBe(true);
		expect(suggestion.mock.lastCall?.[3]).toBe(false);
		await act(async () => finish({ repository: "owner/cedar", clouds: ["codex"] }));
		expect(result.current.choices).toMatchObject({ provider: "codex", cloudIfPossible: true, autoProvider: false });
	});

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
