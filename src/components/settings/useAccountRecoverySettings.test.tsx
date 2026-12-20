// @vitest-environment jsdom
import {
	act,
	cleanup,
	fireEvent,
	render,
	renderHook,
	screen,
	waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { RecoverySettingsSnapshot } from "@/lib/ipc/dureAccountRecovery";
import { testDureBackendRouteAuthority } from "@/test/dureBackendRouteFixtures";
import { useAccountRecoverySettings } from "./useAccountRecoverySettings";
import { AccountRecoverySettings } from "./AccountRecoverySettings";
import { setLang } from "@/lib/i18n";

const mocks = vi.hoisted(() => ({
	get: vi.fn(),
	put: vi.fn(),
	register: vi.fn(),
	profiles: vi.fn(),
	state: {
		accounts: [
			{
				id: "personal",
				name: "Personal",
				provider: "codex",
				dir: "/fixture/accounts/codex-personal",
			},
		],
	},
}));
vi.mock("@/store", () => ({
	useStore: (selector: (state: typeof mocks.state) => unknown) =>
		selector(mocks.state),
}));
vi.mock("@/lib/ipc/dureAccountRecovery", () => ({
	createAccountRecoveryClient: (backendId: string) => ({
		get: (providerId: string, authority?: unknown) =>
			mocks.get(backendId, providerId, authority),
		put: mocks.put,
	}),
}));
vi.mock("@/lib/ipc/dureBackendProfiles", () => ({
	listDureBackendProfiles: mocks.profiles,
}));
vi.mock("@/lib/ipc/dureProviderCredentialProfile", () => ({
	registerDureProviderCredentialProfile: mocks.register,
}));
// Settings shows the editor in Pro.
vi.mock("@/components/workspace/useInterfaceMode", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/components/workspace/useInterfaceMode")>()),
	useInterfaceMode: () => "pro",
}));

function snapshot(
	backend = "local",
	providerId = "codex",
): RecoverySettingsSnapshot {
	return {
		providerId,
		policy: null,
		profiles: [],
		agentRan: null,
		ownConversations: null,
		logins: null,
		routeAuthority: testDureBackendRouteAuthority(
			backend,
			"generation-1",
			backend,
		),
	};
}
beforeEach(() => {
	setLang("en");
	vi.clearAllMocks();
	mocks.profiles.mockResolvedValue([
		{ id: "local", kind: "local", default: true },
		{ id: "team", kind: "ssh", default: false },
	]);
	mocks.get.mockImplementation(async (backend, provider) =>
		snapshot(backend, provider),
	);
	mocks.put.mockImplementation(async (request) => ({
		schemaVersion: 1,
		...request,
		revision: request.expectedRevision + 1,
		activatedAtMs: request.enabled ? 123 : null,
		updatedAtMs: 123,
	}));
	mocks.register.mockResolvedValue({
		kind: "credential_reference",
		reference_id: "personal",
		credential_generation: "generation-personal",
	});
});
afterEach(cleanup);

it("edits the viewed server's allowed account order without selecting or copying personal accounts", async () => {
	const authority = snapshot("team").routeAuthority;
	mocks.profiles.mockResolvedValue([
		{ id: "local", kind: "local", default: false },
		{ id: "team", kind: "ssh", default: true },
	]);
	// Registered under their folders' names, so they read "one" and "two".
	const profiles = ["codex-one", "codex-two"].map((referenceId) => ({
		schemaVersion: 1,
		providerId: "codex",
		referenceId,
		credentialGeneration: `generation-${referenceId}`,
	}));
	mocks.get.mockResolvedValue({ ...snapshot("team"), profiles });
	render(<AccountRecoverySettings />);
	fireEvent.click(await screen.findByRole("checkbox", { name: "one" }));
	fireEvent.click(screen.getByRole("checkbox", { name: "two" }));
	expect(mocks.get).toHaveBeenCalledOnce();
	fireEvent.click(screen.getByRole("button", { name: "Move two up" }));
	fireEvent.click(
		screen.getByRole("switch", { name: "Automatic account recovery · Beta" }),
	);
	fireEvent.click(screen.getByRole("button", { name: "Save" }));
	await waitFor(() => expect(mocks.put).toHaveBeenCalledOnce());
	expect(mocks.get).toHaveBeenCalledWith("team", "codex", undefined);
	expect(mocks.register).not.toHaveBeenCalled();
	expect(mocks.put.mock.calls[0][0]).toMatchObject({
		enabled: true,
		accounts: [{ profile: profiles[1] }, { profile: profiles[0] }],
		continueAfterReset: false,
	});
	expect(mocks.put.mock.calls[0][1]).toEqual(authority);
});

it("saves continuing after a reset on its own, without allowing any account", async () => {
	mocks.profiles.mockResolvedValueOnce([
		{ id: "local", kind: "local", default: false },
		{ id: "team", kind: "ssh", default: true },
	]);
	render(<AccountRecoverySettings />);
	// Codex's runtime reports its reset too, so its policy offers the switch.
	const reset = await screen.findByRole("switch", {
		name: "Continue when the limit resets",
	});
	await waitFor(() => expect(reset.hasAttribute("data-disabled")).toBe(false));
	fireEvent.click(reset);
	fireEvent.click(screen.getByRole("button", { name: "Save" }));
	await waitFor(() => expect(mocks.put).toHaveBeenCalledOnce());
	expect(mocks.get).toHaveBeenCalledWith("team", "codex", undefined);
	expect(mocks.put.mock.calls[0][0]).toMatchObject({
		providerId: "codex",
		enabled: false,
		accounts: [],
		continueAfterReset: true,
	});
	cleanup();
	const view = renderHook(useAccountRecoverySettings);
	await waitFor(() => expect(view.result.current.ready).toBe(true));
	act(() => view.result.current.setProvider("claude"));
	await waitFor(() => expect(view.result.current.ready).toBe(true));
	act(() => view.result.current.setContinueAfterReset(true));
	await act(async () => view.result.current.save());
	expect(mocks.put.mock.calls[1][0]).toMatchObject({
		providerId: "claude",
		enabled: false,
		accounts: [],
		continueAfterReset: true,
	});
});

it("keeps the policy's recovery groups when it saves", async () => {
	const groups = [{ name: "Both jobs", accounts: ["work", "default"] }];
	mocks.get.mockImplementation(async (backend, provider) => ({
		...snapshot(backend, provider),
		policy: {
			schemaVersion: 1,
			providerId: provider,
			revision: 3,
			enabled: false,
			accounts: [],
			continueAfterReset: false,
			groups,
			activatedAtMs: null,
			updatedAtMs: 100,
		},
	}));
	const view = renderHook(useAccountRecoverySettings);
	await waitFor(() => expect(view.result.current.ready).toBe(true));
	act(() => view.result.current.setContinueAfterReset(true));
	await act(async () => view.result.current.save());
	expect(mocks.put.mock.calls[0][0]).toMatchObject({
		expectedRevision: 3,
		continueAfterReset: true,
		groups,
	});
});

it("only offers personal accounts after explicit selection and save on the local server", async () => {
	const view = renderHook(useAccountRecoverySettings);
	await waitFor(() => expect(view.result.current.ready).toBe(true));
	expect(view.result.current.options).toEqual([
		{ id: "personal", name: "Personal" },
	]);
	expect(view.result.current.selected).toEqual([]);
	expect(mocks.register).not.toHaveBeenCalled();
	expect(mocks.put).not.toHaveBeenCalled();
	act(() => {
		view.result.current.setSelected(["personal"]);
		view.result.current.setEnabled(true);
	});
	expect(mocks.register).not.toHaveBeenCalled();
	await act(async () => view.result.current.save());
	expect(mocks.register).toHaveBeenCalledExactlyOnceWith(
		{
			providerId: "codex",
			referenceId: "personal",
			profileDirectoryName: "codex-personal",
		},
		{ profileId: "local", routeAuthority: snapshot().routeAuthority },
	);
	expect(mocks.put).toHaveBeenCalledWith(
		expect.objectContaining({
			providerId: "codex",
			expectedRevision: 0,
			enabled: true,
			accounts: [
				{
					profile: {
						schemaVersion: 1,
						providerId: "codex",
						referenceId: "personal",
						credentialGeneration: "generation-personal",
					},
					name: "Personal",
				},
			],
		}),
		snapshot().routeAuthority,
	);
});

it("joining a remote server neither lists nor copies personal credentials", async () => {
	const profile = {
		schemaVersion: 1 as const,
		providerId: "codex",
		referenceId: "shared",
		credentialGeneration: "server-generation",
	};
	mocks.get.mockImplementation(async (backend, provider) => ({
		...snapshot(backend, provider),
		profiles: backend === "team" ? [profile] : [],
	}));
	const view = renderHook(useAccountRecoverySettings);
	await waitFor(() => expect(view.result.current.ready).toBe(true));
	act(() => view.result.current.setBackendId("team"));
	await waitFor(() => expect(view.result.current.ready).toBe(true));
	// Nothing names this login: the screen shows it as unnamed.
	expect(view.result.current.options).toEqual([
		{ id: "shared", name: "shared", unnamed: true },
	]);
	expect(mocks.register).not.toHaveBeenCalled();
	act(() => {
		view.result.current.setSelected(["shared"]);
		view.result.current.setEnabled(true);
	});
	await act(async () => view.result.current.save());
	expect(mocks.register).not.toHaveBeenCalled();
	expect(mocks.put).toHaveBeenCalledWith(
		expect.objectContaining({ accounts: [{ profile, name: "shared" }] }),
		snapshot("team").routeAuthority,
	);
});

it("does not save an old server snapshot while the newly selected server is loading", async () => {
	let resolve!: (next: RecoverySettingsSnapshot) => void;
	mocks.get.mockImplementation((backend, provider) =>
		backend === "team"
			? new Promise<RecoverySettingsSnapshot>((finish) => {
					resolve = finish;
				})
			: Promise.resolve(snapshot(backend, provider)),
	);
	const view = renderHook(useAccountRecoverySettings);
	await waitFor(() => expect(view.result.current.ready).toBe(true));
	act(() => view.result.current.setBackendId("team"));
	expect(view.result.current.ready).toBe(false);
	await act(async () => view.result.current.save());
	expect(mocks.put).not.toHaveBeenCalled();
	await act(async () => resolve(snapshot("team")));
	expect(view.result.current.ready).toBe(true);
});

it("keeps a policy conflict visible without retrying the write", async () => {
	mocks.put.mockRejectedValueOnce(new Error("provider_recovery_conflict"));
	const view = renderHook(useAccountRecoverySettings);
	await waitFor(() => expect(view.result.current.ready).toBe(true));
	await act(async () => view.result.current.save());
	expect(view.result.current.error).toContain("provider_recovery_conflict");
	expect(mocks.put).toHaveBeenCalledOnce();
});
