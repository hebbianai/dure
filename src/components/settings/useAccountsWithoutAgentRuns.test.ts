// @vitest-environment jsdom
import { renderHook, waitFor } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import type { AccountProfile } from "@/types";

const { get, listProfiles } = vi.hoisted(() => ({
	get: vi.fn(),
	listProfiles: vi.fn(),
}));
vi.mock("@/lib/ipc/dureBackendProfiles", () => ({
	listDureBackendProfiles: listProfiles,
}));
vi.mock("@/lib/ipc/dureAccountRecovery", () => ({
	createAccountRecoveryClient: (profileId: string) => ({
		get: (provider: string) => get(profileId, provider),
	}),
}));

import { useAccountsWithoutAgentRuns } from "./useAccountsWithoutAgentRuns";

const account = (id: string, provider: AccountProfile["provider"]) =>
	({
		id,
		provider,
		name: id,
		dir: `/accounts/${provider}-${id}`,
	}) as AccountProfile;
const profile = (referenceId: string, providerId: string) => ({
	schemaVersion: 1,
	providerId,
	referenceId,
	credentialGeneration: `generation-${referenceId}`,
});

it("names the accounts this computer's backend ran no Agent on", async () => {
	listProfiles.mockResolvedValue([
		{ id: "team", default: true, kind: "ssh" },
		{ id: "local", default: false, kind: "local" },
	]);
	get.mockImplementation(async (_backend: string, provider: string) =>
		provider === "claude"
			? { agentRan: [profile("acc-used", "claude")] }
			: // A backend that predates the list says nothing.
				{ agentRan: null },
	);
	const accounts = [
		account("acc-used", "claude"),
		account("acc-new", "claude"),
		account("acc-codex", "codex"),
	];
	const { result } = renderHook(() => useAccountsWithoutAgentRuns(accounts));
	await waitFor(() => expect([...result.current]).toEqual(["acc-new"]));
	expect(get.mock.calls).toEqual([
		["local", "claude"],
		["local", "codex"],
	]);
});

it("names none when the backend cannot answer", async () => {
	listProfiles.mockResolvedValue([
		{ id: "local", default: true, kind: "local" },
	]);
	get.mockRejectedValue(new Error("backend unavailable"));
	const accounts = [account("acc-new", "claude")];
	const { result } = renderHook(() => useAccountsWithoutAgentRuns(accounts));
	await waitFor(() => expect(get).toHaveBeenCalled());
	expect([...result.current]).toEqual([]);
});
