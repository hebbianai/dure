// @vitest-environment jsdom
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { testDureBackendProfile, testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import type { NewAgentChoices } from "@/lib/work/newAgentDraft";
import { dureBackendAnswers } from "@/lib/ipc/dureBackendAnswers";
import { useProviderSuggestion } from "./useProviderSuggestion";

const api = vi.hoisted(() => ({ profiles: vi.fn(), level: vi.fn(), suggest: vi.fn(), route: vi.fn() }));
vi.mock("@/lib/ipc/dureBackendProfiles", async (original) => ({
	...await original<typeof import("@/lib/ipc/dureBackendProfiles")>(),
	listDureBackendProfiles: api.profiles,
}));
vi.mock("@/lib/ipc/dureAgentStart", () => ({ createAgentStartClient: () => ({ suggestProvider: api.suggest, suggestWorkLevel: api.level }) }));
vi.mock("@/lib/agents/projectBackend", () => ({ resolveProjectBackend: api.route }));

const choice: NewAgentChoices = {
	provider: "codex", hostId: null, projectId: null, accountId: null, accountChoice: "app_selected",
	name: null, permission: "inherit", model: null, effort: null, reportsTo: null,
};
const route = testDureBackendRouteAuthority("qa", "one");
beforeEach(() => {
	vi.resetAllMocks();
	api.profiles.mockResolvedValue([testDureBackendProfile("local", "local", { offersProviderChoice: true })]);
	api.route.mockResolvedValue(route);
});
afterEach(cleanup);

it("previews the pins together on the selected host and separates direct and queued capability", async () => {
	const workLevel = { kind: "hard", providerId: "codex", executionProfile: { kind: "provider_default" } } as const;
	const selected = { ...choice, hostId: "remote", projectId: "project", autoProvider: true, workLevel,
		interactionPreference: "native_cli" as const, effort: "high" };
	const host = testDureBackendProfile("studio", "ssh", { offersProviderChoice: true, offersWorkLevelChoice: true });
	const remote = testDureBackendRouteAuthority("desk", "3", "studio");
	api.route.mockResolvedValue(remote);
	api.level.mockResolvedValue({ provider: "codex", model: "one", levelRevision: 7 });
	const { result, rerender } = renderHook((profile: typeof host) =>
		useProviderSuggestion(true, "studio", selected, true, false, profile), { initialProps: host });
	await waitFor(() => expect(result.current.levelPick?.levelRevision).toBe(7));
	expect(api.level).toHaveBeenCalledExactlyOnceWith({
		permissionOverride: "require_approvals", workLevel, effort: "high", projectId: "project", interactionPreference: "native_cli",
	}, remote);
	expect(result.current.queuedLevels).toBe(false);
	rerender({ ...host, offersQueuedWorkLevelChoice: true });
	expect(result.current.queuedLevels).toBe(true);
	rerender({ ...host, offersWorkLevelChoice: undefined, offersQueuedWorkLevelChoice: true });
	expect(result.current).toMatchObject({ queuedLevels: false, missing: true, enabled: false });
	expect(api.suggest).not.toHaveBeenCalled();
});

it.each([{}, { offersProviderChoice: true as const, protocolSupported: false }])(
	"never converts an explicit Auto pick to a start on an old host",
	async (profile) => {
		api.profiles.mockResolvedValue([testDureBackendProfile("local", "local", profile)]);
		const { result, rerender } = renderHook((value: NewAgentChoices) =>
			useProviderSuggestion(true, "local", value, true), { initialProps: choice });
		await waitFor(() => expect(result.current.pending).toBe(false));
		expect(result.current).toMatchObject({ supported: false, enabled: false, missing: false });
		rerender({ ...choice, autoProvider: true });
		expect(result.current.missing).toBe(true);
		expect(api.suggest).not.toHaveBeenCalled();
	},
);

it("asks only the latest question after a slow answer and never overlaps lookups", async () => {
	let finish!: (answer: unknown) => void;
	const old = new Promise((resolve) => { finish = resolve; });
	api.suggest.mockReturnValueOnce(old).mockResolvedValueOnce({ provider: "codex" });
	const { result, rerender } = renderHook((value: NewAgentChoices) =>
		useProviderSuggestion(true, "local", value, value.autoProvider !== false), { initialProps: choice });
	await waitFor(() => expect(api.suggest).toHaveBeenCalledWith("require_approvals", route, undefined, undefined));
	rerender({ ...choice, permission: "bypass_approvals" });
	rerender({ ...choice, permission: "auto_edit" });
	await act(async () => {});
	expect(api.suggest).toHaveBeenCalledTimes(1);
	expect(result.current.pending).toBe(true);
	await act(async () => finish({ provider: "claude" }));
	await waitFor(() => expect(result.current.pick?.provider).toBe("codex"));
	expect(api.suggest).toHaveBeenLastCalledWith("auto_edit", route, undefined, undefined);
	rerender({ ...choice, permission: "auto_edit", name: "edited" });
	expect(api.suggest).toHaveBeenCalledTimes(2);
	rerender({ ...choice, autoProvider: false });
	expect(result.current.pick).toBeUndefined();
	expect(result.current.enabled).toBe(false);
});

it("asks again when Terminal becomes a requirement for this start", async () => {
	api.suggest.mockResolvedValueOnce({ provider: "claude" }).mockResolvedValueOnce({ provider: "codex" });
	const { result, rerender } = renderHook((value: NewAgentChoices) =>
		useProviderSuggestion(true, "local", value, true), { initialProps: choice });
	await waitFor(() => expect(result.current.pick?.provider).toBe("claude"));
	rerender({ ...choice, interactionPreference: "native_cli" });
	expect(result.current.pick).toBeUndefined();
	await waitFor(() => expect(result.current.pick?.provider).toBe("codex"));
	expect(api.suggest).toHaveBeenLastCalledWith("require_approvals", route, undefined, "native_cli");
});

it("drops the waiting question if a provider is picked by hand", async () => {
	let finish!: (answer: unknown) => void;
	api.suggest.mockReturnValueOnce(new Promise((resolve) => { finish = resolve; }));
	const { result, rerender } = renderHook((value: NewAgentChoices) =>
		useProviderSuggestion(true, "local", value, value.autoProvider !== false), { initialProps: choice });
	await waitFor(() => expect(api.suggest).toHaveBeenCalledTimes(1));
	rerender({ ...choice, permission: "auto_edit" });
	rerender({ ...choice, autoProvider: false });
	await act(async () => finish({ provider: "claude" }));
	expect(api.suggest).toHaveBeenCalledTimes(1);
	expect(result.current.pick).toBeUndefined();
	expect(result.current.enabled).toBe(false);
});

it.each(["agent_spawn_no_provider_room", "future_failure"])(
	"keeps Auto for the start when the preview returns %s", async (code) => {
		const error = Object.assign(new Error(), { code });
		api.suggest.mockRejectedValue(error);
		const { result } = renderHook(() => useProviderSuggestion(true, "local", choice, true));
		await waitFor(() => expect(result.current.error).toBe(error));
		expect(result.current).toMatchObject({ enabled: true, pending: false, missing: false, pick: undefined });
	},
);

it("skips cloud and parented drafts and refuses a changed route without using it", async () => {
	api.route.mockResolvedValue(testDureBackendRouteAuthority("two", "one", "other"));
	const { result, rerender } = renderHook((value: NewAgentChoices) =>
		useProviderSuggestion(true, "local", value, true), { initialProps: { ...choice, reportsTo: "parent" } as NewAgentChoices });
	rerender({ ...choice, cloud: { kind: "cloud" } });
	rerender({ ...choice, cloudIfPossible: true });
	expect(api.profiles).not.toHaveBeenCalled();
	rerender(choice);
	await waitFor(() => expect(result.current.missing).toBe(true));
	expect(api.suggest).not.toHaveBeenCalled();
});

it("asks once on closing setup and never replays an old refusal", async () => {
	api.suggest.mockRejectedValueOnce(new Error("setup")).mockResolvedValueOnce({ provider: "antigravity" });
	const { result } = renderHook(() => useProviderSuggestion(true, "local", choice, true));
	await waitFor(() => expect(result.current.error).toBeDefined());
	act(() => result.current.afterSetup());
	await waitFor(() => expect(result.current.pick).toEqual({ provider: "antigravity" }));
	expect(result.current.error).toBeUndefined();
	expect(api.suggest).toHaveBeenCalledTimes(2);
});

it.each(["backend_request_deadline_exceeded", "backend_transport_timeout", "agent_spawn_provider_checking"])(
	"refreshes a read once after %s and sends no task", async (code) => {
		vi.useFakeTimers();
		try {
			const error = Object.assign(new Error(), { code });
			api.suggest.mockRejectedValue(error);
			const { result } = renderHook(() => useProviderSuggestion(true, "local",
				{ ...choice, projectId: "project", interactionPreference: "native_cli" }, true));
			await act(async () => {});
			expect(api.suggest).toHaveBeenCalledWith("require_approvals", route, "project", "native_cli");
			expect(result.current.pending).toBe(true);
			await act(() => vi.advanceTimersByTimeAsync(2999));
			expect(api.suggest).toHaveBeenCalledOnce();
			await act(() => vi.advanceTimersByTimeAsync(6000));
			expect(api.suggest).toHaveBeenCalledTimes(2);
			expect(result.current.error).toBe(error);
		} finally {
			vi.useRealTimers();
		}
	},
);

it("keeps a partial pick while checking and cancels its refresh on a same-host project change", async () => {
	vi.useFakeTimers();
	try {
		api.suggest.mockResolvedValueOnce({ provider: "claude", notice: { leftOut: [{}] } })
			.mockResolvedValueOnce({ provider: "codex" });
		const { result, rerender } = renderHook((projectId: string) =>
			useProviderSuggestion(true, "local", { ...choice, projectId }, true), { initialProps: "one" });
		await act(async () => {});
		expect(result.current.pick?.provider).toBe("claude");
		rerender("two");
		expect(result.current.pick).toBeUndefined();
		await act(() => vi.advanceTimersByTimeAsync(6100));
		expect(api.suggest).toHaveBeenCalledTimes(2);
		expect(api.suggest).toHaveBeenLastCalledWith("require_approvals", route, "two", undefined);
		expect(result.current.pick?.provider).toBe("codex");
	} finally {
		vi.useRealTimers();
	}
});

it.each(["missing", "unreadable", "unsupported", "manual"])(
	"handles a %s first profile on the first backend answer without polling", async (reason) => {
		// The last answer survives unmount, even when the next case starts in the same millisecond.
		const profile = `local-${reason}`;
		api.profiles.mockResolvedValue([testDureBackendProfile(profile, "local", { offersProviderChoice: true })]);
		api.route.mockResolvedValue(testDureBackendRouteAuthority("qa", "one", profile));
		if (reason === "unreadable") api.profiles.mockRejectedValueOnce(new Error());
		else api.profiles.mockResolvedValueOnce(reason === "unsupported"
			? [testDureBackendProfile(profile, "local")] : []);
		api.suggest.mockResolvedValue({ provider: "claude" });
		const { result, rerender } = renderHook((wanted: boolean) =>
			useProviderSuggestion(true, profile, choice, wanted), { initialProps: true });
		await act(async () => {});
		expect(api.profiles).toHaveBeenCalledOnce();
		if (reason === "manual") rerender(false);
		await act(async () => dureBackendAnswers.note(profile, Date.now() + 1));
		if (reason === "missing" || reason === "unreadable") {
			expect(result.current.pick?.provider).toBe("claude");
			expect(api.suggest).toHaveBeenCalledOnce();
		} else expect(api.suggest).not.toHaveBeenCalled();
		await act(async () => dureBackendAnswers.note(profile, Date.now() + 2));
		expect(api.profiles).toHaveBeenCalledTimes(reason === "unsupported" ? 1 : 2);
	},
);

it("hands over to Send without a fresh suggestion when the same draft is released", async () => {
	vi.useFakeTimers();
	try {
		api.suggest.mockRejectedValue(Object.assign(new Error(), { code: "agent_spawn_provider_checking" }));
		const { rerender } = renderHook((preparing: boolean) =>
			useProviderSuggestion(true, "local", choice, true, preparing), { initialProps: false });
		await act(async () => {});
		expect(api.suggest).toHaveBeenCalledOnce();
		rerender(true);
		rerender(false);
		await act(() => vi.advanceTimersByTimeAsync(6500));
		expect(api.suggest).toHaveBeenCalledOnce();
	} finally {
		vi.useRealTimers();
	}
});

it("requires the same server profile and protocol that resolved the route without another catalog read", async () => {
	const server = testDureBackendProfile("studio", "ssh", { offersProviderChoice: true });
	const choices = { ...choice, hostId: "ssh-studio", projectId: "cedar" };
	const exact = testDureBackendRouteAuthority("qa", "one", "studio");
	api.route.mockResolvedValue(exact);
	api.suggest.mockResolvedValue({ provider: "codex" });
	const { result, rerender } = renderHook((profile: typeof server) =>
		useProviderSuggestion(true, "studio", choices, true, false, profile),
		{ initialProps: { ...server, protocolSupported: false } });
	expect(result.current.supported).toBe(false);
	rerender({ ...server, id: "other" });
	expect(result.current.supported).toBe(false);
	rerender(server);
	await waitFor(() => expect(result.current.pick?.provider).toBe("codex"));
	expect(api.suggest).toHaveBeenCalledExactlyOnceWith("require_approvals", exact, "cedar", undefined);
	expect(api.profiles).not.toHaveBeenCalled();
});

it("distinguishes the first profile read from a supported suggestion and an older host", async () => {
	let answer!: (entries: unknown[]) => void;
	api.profiles.mockReturnValueOnce(new Promise((resolve) => { answer = resolve; }));
	const { result } = renderHook(() => useProviderSuggestion(true, "local", choice, true));
	expect(result.current).toMatchObject({ checkingProfile: true, supported: false, enabled: false });
	await act(async () => answer([testDureBackendProfile("local", "local")]));
	expect(result.current).toMatchObject({ older: true, supported: false, enabled: false, pending: false });
	expect(result.current.checkingProfile).toBeFalsy();
	expect(api.suggest).not.toHaveBeenCalled();
});

it("waits for a deliberate retry after the local profile is missing twice", async () => {
	api.profiles.mockResolvedValueOnce([]).mockResolvedValueOnce([]);
	api.suggest.mockResolvedValue({ provider: "claude" });
	const { result } = renderHook(() => useProviderSuggestion(true, "local", choice, true));
	await act(async () => {});
	await act(async () => dureBackendAnswers.note("local", Date.now() + 1));
	expect(api.profiles).toHaveBeenCalledTimes(2);
	expect(api.suggest).not.toHaveBeenCalled();
	expect(result.current.retryProfile).toBeTypeOf("function");
	await act(async () => result.current.retryProfile?.());
	expect(result.current.pick?.provider).toBe("claude");
	expect(api.profiles).toHaveBeenCalledTimes(3);
	expect(result.current.retryProfile).toBeUndefined();
});
