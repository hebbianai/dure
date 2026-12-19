import { afterEach, beforeEach, expect, it, vi } from "vitest";

const { forget, get, openRemoval, put } = vi.hoisted(() => ({
	forget: vi.fn(async () => {}),
	get: vi.fn(),
	openRemoval: vi.fn(() => true),
	put: vi.fn(async () => ({})),
}));
vi.mock("@/lib/ipc/dureAccountRecovery", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc/dureAccountRecovery")>()),
	createAccountRecoveryClient: () => ({ get, put }),
}));
vi.mock("@/lib/agents/accountRename", () => ({ forgetAccountName: forget }));
vi.mock("@/lib/agents/providerSignIn", () => ({ openProviderAccountRemoval: openRemoval }));

import type {
	RecoveryPolicy,
	RecoveryProfile,
} from "@/lib/agents/accountRecoveryContract";
import { useStore } from "@/store";
import type { AccountProfile } from "@/types";
import { accountInRecovery, removeAccountFromApp } from "./accountRemoval";

const work: AccountProfile = {
	id: "acc-work",
	provider: "codex",
	name: "Work",
	dir: "/Users/me/.dure/accounts/codex-work",
};
const login = (referenceId: string, generation = "work"): RecoveryProfile => ({
	schemaVersion: 1,
	providerId: "codex",
	referenceId,
	credentialGeneration: `credential-v1-${generation}`,
});
const policyOf = (
	accounts: string[],
	groups: RecoveryPolicy["groups"] = [],
): RecoveryPolicy => ({
	schemaVersion: 1,
	providerId: "codex",
	revision: 7,
	enabled: true,
	accounts: accounts.map((id) => ({
		profile: login(id, id === "acc-home" ? "home" : "work"),
		name: id,
	})),
	continueAfterReset: true,
	groups,
	activatedAtMs: 1,
	updatedAtMs: 1,
});
/** The registry as last read, and the backend's policy now. */
const registryWith = (policy: RecoveryPolicy, profiles = [login("acc-work"), login("acc-home", "home")]) => {
	get.mockResolvedValue({ policy, routeAuthority: "route" });
	return [{ providerId: "codex", profiles, policy }];
};

beforeEach(() => useStore.setState({ accounts: [work] }));
afterEach(() => {
	vi.clearAllMocks();
	openRemoval.mockReturnValue(true);
});

it("takes every ID of the login out of the policy's accounts and groups, and drops a group left with one", async () => {
	const policy = policyOf(
		["acc-work", "acc-work-laptop", "acc-home"],
		[
			{ name: "pair", accounts: ["acc-work-laptop", "acc-home"] },
			{ name: "trio", accounts: ["default", "acc-work", "acc-home"] },
		],
	);
	const registry = registryWith(policy, [
		login("acc-work"),
		login("acc-work-laptop"),
		login("acc-home", "home"),
	]);
	expect(accountInRecovery(work, registry)).toBe(true);
	expect(await removeAccountFromApp(work, registry)).toBe("removed");
	expect(put).toHaveBeenCalledWith(
		expect.objectContaining({
			providerId: "codex",
			expectedRevision: 7,
			enabled: true,
			continueAfterReset: true,
			accounts: [policy.accounts[2]],
			groups: [{ name: "trio", accounts: ["default", "acc-home"] }],
		}),
		"route",
	);
	expect(useStore.getState().accounts).toEqual([]);
	expect(forget).toHaveBeenCalledWith(work, registry);
});

it("writes the policy as the backend has it now, which may name the login no more", async () => {
	const registry = registryWith(policyOf(["acc-work"]));
	get.mockResolvedValue({ policy: policyOf(["acc-home"]), routeAuthority: "route" });
	expect(await removeAccountFromApp(work, registry)).toBe("removed");
	expect(put).not.toHaveBeenCalled();
});

it("leaves the policy alone for a login it doesn't name, or one the next sync lists again", async () => {
	const elsewhere = registryWith(policyOf(["acc-home"]));
	expect(accountInRecovery(work, elsewhere)).toBe(false);
	expect(await removeAccountFromApp(work, elsewhere)).toBe("removed");

	useStore.setState({ accounts: [work] });
	// The CLI registered its folder too: the login comes back, in recovery.
	const back = registryWith(policyOf(["acc-work"]), [login("acc-work"), login("codex-work")]);
	expect(accountInRecovery(work, back)).toBe(false);
	expect(await removeAccountFromApp(work, back)).toBe("removed");
	expect(get).not.toHaveBeenCalled();
	expect(put).not.toHaveBeenCalled();
});

it("keeps the account when the policy can't be written, and its name too", async () => {
	const registry = registryWith(policyOf(["acc-work"]));
	put.mockRejectedValueOnce(new Error("revision changed"));
	expect(await removeAccountFromApp(work, registry)).toBe("recovery_failed");
	expect(useStore.getState().accounts).toEqual([work]);
	expect(forget).not.toHaveBeenCalled();
	expect(openRemoval).not.toHaveBeenCalled();
});

it("keeps an account whose sign-in Dure keeps when no pane opens to remove it", async () => {
	const agy: AccountProfile = { ...work, id: "acc-agy", provider: "antigravity" };
	useStore.setState({ accounts: [agy] });
	openRemoval.mockReturnValue(false);
	expect(await removeAccountFromApp(agy, undefined)).toBe("unopened");
	expect(useStore.getState().accounts).toEqual([agy]);
	expect(forget).not.toHaveBeenCalled();
	openRemoval.mockReturnValue(true);
	expect(await removeAccountFromApp(agy, undefined)).toBe("removed");
	expect(openRemoval).toHaveBeenCalledWith(agy);
	expect(useStore.getState().accounts).toEqual([]);
});
