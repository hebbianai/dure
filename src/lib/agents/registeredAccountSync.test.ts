// @vitest-environment jsdom
import { renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const { get, listProfiles, appHome, rename } = vi.hoisted(() => ({
	get: vi.fn(),
	listProfiles: vi.fn(),
	appHome: vi.fn(),
	rename: vi.fn(),
}));
vi.mock("@/lib/ipc/dureProviderCredentialProfile", () => ({
	renameDureProviderCredentialProfile: rename,
}));
vi.mock("@/lib/ipc/dureBackendProfiles", () => ({
	listDureBackendProfiles: listProfiles,
}));
vi.mock("@/lib/ipc/dureAccountRecovery", () => ({
	createAccountRecoveryClient: (profileId: string) => ({
		get: (provider: string) => get(profileId, provider),
	}),
}));
vi.mock("@/lib/ipc/hmux", () => ({ appHomeInfo: appHome }));

import { accountProviders } from "@/lib/agents/providers";
import { useStore } from "@/store";
import {
	syncRegisteredAccounts,
	useRegisteredAccountSync,
} from "./registeredAccountSync";
import { testDureBackendProfile } from "@/test/dureBackendRouteFixtures";

const profile = (referenceId: string, providerId = "claude") => ({
	schemaVersion: 1,
	providerId,
	referenceId,
	credentialGeneration: `generation-${referenceId}`,
});
const snapshot = (providerId: string, profiles: unknown[]) => ({
	providerId,
	policy: null,
	profiles,
	agentRan: null,
});

beforeEach(() => {
	appHome.mockResolvedValue({ appRoot: "/Users/me/.dure" });
	listProfiles.mockResolvedValue([
		testDureBackendProfile("team", "ssh", { default: true }),
		testDureBackendProfile("local", "local"),
	]);
});
afterEach(() => {
	vi.clearAllMocks();
	useStore.setState({ accounts: [], activeAccounts: {} });
});

it("lists the logins this computer's backend registered from the CLI", async () => {
	useStore.setState({
		accounts: [
			{ id: "acc-app", provider: "claude", name: "app", dir: "/Users/me/.dure/accounts/claude-app" },
		],
	});
	get.mockImplementation(async (_backend: string, provider: string) =>
		provider === "claude"
			? snapshot("claude", [profile("acc-app"), profile("claude-cli")])
			: Promise.reject(new Error("unsupported provider")),
	);
	const snapshots = await syncRegisteredAccounts();
	// Every account provider is asked on the local backend; one that cannot
	// answer is left out.
	expect(get.mock.calls).toEqual(
		accountProviders().map((provider) => ["local", provider]),
	);
	expect(snapshots.map(({ providerId }) => providerId)).toEqual(["claude"]);
	expect(useStore.getState().accounts).toEqual([
		{ id: "acc-app", provider: "claude", name: "app", dir: "/Users/me/.dure/accounts/claude-app" },
		{ id: "claude-cli", provider: "claude", name: "cli", dir: "/Users/me/.dure/accounts/claude-cli" },
	]);
});

it("takes the names the backend keeps, and hands an unnamed login its account's name once (#2659)", async () => {
	rename.mockResolvedValue("Home");
	useStore.setState({
		accounts: [
			{ id: "acc-work", provider: "claude", name: "Work", dir: "/Users/me/.dure/accounts/claude-work" },
			{ id: "acc-home", provider: "claude", name: "Home", dir: "/Users/me/.dure/accounts/claude-home" },
		],
	});
	get.mockImplementation(async (_backend: string, provider: string) =>
		provider === "claude"
			? {
					...snapshot("claude", [profile("acc-work"), profile("acc-home")]),
					names: new Map([["generation-acc-work", "Office"]]),
				}
			: snapshot(provider, []),
	);
	await syncRegisteredAccounts();
	expect(useStore.getState().accounts.map(({ name }) => name)).toEqual([
		"Office",
		"Home",
	]);
	expect(rename).toHaveBeenCalledTimes(1);
	expect(rename).toHaveBeenCalledWith(
		{ providerId: "claude", referenceId: "acc-home", name: "Home" },
		{ profileId: "local" },
	);
});

it("keeps a rename made while the registry was read", async () => {
	const work = { id: "acc-work", provider: "claude" as const, name: "Work", dir: "/Users/me/.dure/accounts/claude-work" };
	useStore.setState({ accounts: [work] });
	get.mockImplementation(async (_backend: string, provider: string) => {
		if (provider !== "claude") return snapshot(provider, []);
		// The person renames it on the Accounts page as the old name is read.
		useStore.getState().renameAccount("acc-work", "Office");
		return {
			...snapshot("claude", [profile("acc-work")]),
			names: new Map([["generation-acc-work", "Work"]]),
		};
	});
	await syncRegisteredAccounts();
	expect(useStore.getState().accounts.map(({ name }) => name)).toEqual(["Office"]);
	expect(rename).not.toHaveBeenCalled();
});

it("renames nothing on a backend that keeps no names", async () => {
	useStore.setState({
		accounts: [
			{ id: "acc-work", provider: "claude", name: "Work", dir: "/Users/me/.dure/accounts/claude-work" },
		],
	});
	get.mockImplementation(async (_backend: string, provider: string) =>
		snapshot(provider, provider === "claude" ? [profile("acc-work")] : []),
	);
	await syncRegisteredAccounts();
	expect(useStore.getState().accounts.map(({ name }) => name)).toEqual(["Work"]);
	expect(rename).not.toHaveBeenCalled();
});

it("adds nothing without a backend on this computer", async () => {
	listProfiles.mockResolvedValue([
		testDureBackendProfile("team", "ssh", { default: true }),
	]);
	expect(await syncRegisteredAccounts()).toEqual([]);
	expect(get).not.toHaveBeenCalled();
	expect(useStore.getState().accounts).toEqual([]);
});

it("reads again each time the list opens, and keeps the latest snapshots", async () => {
	get.mockImplementation(async (_backend: string, provider: string) =>
		snapshot(provider, []),
	);
	const { result, rerender } = renderHook(
		({ open }) => useRegisteredAccountSync(open),
		{ initialProps: { open: false } },
	);
	expect(result.current).toBeUndefined();
	expect(listProfiles).not.toHaveBeenCalled();
	rerender({ open: true });
	await waitFor(() => expect(result.current).toHaveLength(accountProviders().length));
	expect(result.current?.[0].profiles).toEqual([]);
	// Registered from the CLI while the list was closed.
	get.mockImplementation(async (_backend: string, provider: string) =>
		snapshot(provider, provider === "claude" ? [profile("claude-cli")] : []),
	);
	rerender({ open: false });
	rerender({ open: true });
	await waitFor(() =>
		expect(
			result.current?.find(({ providerId }) => providerId === "claude")?.profiles,
		).toEqual([profile("claude-cli")]),
	);
	expect(listProfiles).toHaveBeenCalledTimes(2);
	expect(useStore.getState().accounts.map(({ id }) => id)).toEqual(["claude-cli"]);
});
