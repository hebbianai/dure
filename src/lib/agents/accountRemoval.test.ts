import { afterEach, beforeEach, expect, it, vi } from "vitest";

const { forget, get, openRemoval, put } = vi.hoisted(() => ({
	forget: vi.fn(async () => {}),
	get: vi.fn(),
	openRemoval: vi.fn(async (_removal: unknown) => true),
	put: vi.fn(async () => ({})),
}));
vi.mock("@/lib/ipc/dureAccountRecovery", async (importOriginal) => ({
	...(await importOriginal<typeof import("@/lib/ipc/dureAccountRecovery")>()),
	createAccountRecoveryClient: () => ({ get, put }),
}));
vi.mock("@/lib/agents/accountRename", () => ({ forgetAccountName: forget }));

import type {
	RecoveryPolicy,
	RecoveryProfile,
} from "@/lib/agents/accountRecoveryContract";
import { providerAccountRemoval } from "@/lib/agents/providerSignIn";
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
const defaultLogins = [login("acc-work"), login("acc-home", "home")];
/** What the backend reads now. */
const backendHas = (policy: RecoveryPolicy | null, profiles = defaultLogins) =>
	get.mockImplementation(async (providerId: string) =>
		providerId === "codex"
			? { providerId, policy, profiles, routeAuthority: "route" }
			: { providerId, policy: null, profiles: [], routeAuthority: "route" },
	);
/** The registry as last read, which the backend still has. */
const registryWith = (policy: RecoveryPolicy, profiles = defaultLogins) => {
	backendHas(policy, profiles);
	return [{ providerId: "codex", profiles, policy }];
};

let listedWhileNameWent: boolean[] = [];
beforeEach(() => {
	useStore.setState({ accounts: [work], accountsToForget: [] });
	listedWhileNameWent = [];
	forget.mockImplementation(async () => {
		listedWhileNameWent.push(useStore.getState().accounts.length > 0);
	});
});
const queued = () => useStore.getState().accountsToForget;
afterEach(() => {
	vi.clearAllMocks();
	openRemoval.mockResolvedValue(true);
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
	expect(await removeAccountFromApp(work, registry, openRemoval)).toBe("removed");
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
	// The backend is to forget the account's ID, after its name, found by
	// that ID (#3202).
	expect(queued()).toEqual([{ id: "acc-work", provider: "codex" }]);
	expect(listedWhileNameWent).toEqual([true]);
});

it.each([
	"goOnWith",
	"terminalsGoOnWith",
] as const)("takes the login out of what another provider's agents go on with, and nothing else of theirs: %s (#2857)", async (list) => {
	const home = { profile: login("acc-home", "home"), name: "acc-home" };
	const claude = {
		providerId: "claude",
		profiles: [],
		policy: { ...policyOf([]), providerId: "claude", revision: 3, enabled: false },
		goOnWith: [home],
		terminalsGoOnWith: [home],
		[list]: [{ profile: login("acc-work-laptop"), name: "acc-work-laptop" }, home],
		routeAuthority: "route",
	};
	const codex = {
		providerId: "codex",
		profiles: [login("acc-work"), login("acc-work-laptop"), login("acc-home", "home")],
		policy: null,
		goOnWith: [],
		terminalsGoOnWith: [],
		routeAuthority: "route",
	};
	get.mockImplementation(async (providerId: string) =>
		providerId === "claude"
			? claude
			: { ...codex, providerId, ...(providerId !== "codex" && { profiles: [] }) },
	);
	expect(accountInRecovery(work, [codex, claude])).toBe(true);
	expect(await removeAccountFromApp(work, [codex, claude], openRemoval)).toBe("removed");
	expect(put).toHaveBeenCalledOnce();
	expect(put).toHaveBeenCalledWith(
		expect.objectContaining({
			providerId: "claude",
			expectedRevision: 3,
			enabled: false,
			continueAfterReset: true,
			goOnWith: [home],
			terminalsGoOnWith: [home],
		}),
		"route",
	);
});

it("queues the forget even when the name could not go", async () => {
	registryWith(policyOf(["acc-home"]));
	forget.mockRejectedValueOnce(new Error("backend offline"));
	expect(await removeAccountFromApp(work, undefined, openRemoval)).toBe("removed");
	expect(queued()).toEqual([{ id: "acc-work", provider: "codex" }]);
});

it("keeps a removed account out of a registry read from before its forget lands (#3202)", async () => {
	const root = "/Users/me/.dure/accounts";
	const imported: AccountProfile = { ...work, id: "codex-work", name: "work" };
	useStore.setState({ accounts: [imported] });
	const read = registryWith(policyOf([]), [login("codex-work")]);
	expect(await removeAccountFromApp(imported, read, openRemoval)).toBe("removed");
	const relist = () =>
		useStore.getState().addRegisteredLogins({
			providerId: "codex",
			profiles: [login("codex-work")],
			policy: null,
			accountsRoot: root,
		});
	relist();
	expect(useStore.getState().accounts).toEqual([]);
	// Once the backend forgot it, its registry lists it no more; a login it
	// still lists is the person's again.
	useStore.getState().settleAccountForget(imported);
	relist();
	expect(useStore.getState().accounts.map(({ id }) => id)).toEqual(["codex-work"]);
});

it("writes the policy as the backend has it now, which may name the login no more", async () => {
	const registry = registryWith(policyOf(["acc-work"]));
	backendHas(policyOf(["acc-home"]));
	expect(await removeAccountFromApp(work, registry, openRemoval)).toBe("removed");
	expect(put).not.toHaveBeenCalled();
});

it("asks the backend, so a policy written since the page read it, or a registry it couldn't read, still lets the login go", async () => {
	const older = registryWith(policyOf(["acc-home"]));
	backendHas(policyOf(["acc-work", "acc-home"]));
	expect(accountInRecovery(work, older)).toBe(false);
	expect(await removeAccountFromApp(work, older, openRemoval)).toBe("removed");
	expect(put).toHaveBeenLastCalledWith(
		expect.objectContaining({ accounts: [policyOf(["acc-home"]).accounts[0]] }),
		"route",
	);

	useStore.setState({ accounts: [work] });
	expect(await removeAccountFromApp(work, undefined, openRemoval)).toBe("removed");
	expect(put).toHaveBeenCalledTimes(2);
});

it("when the backend can't answer, goes by the registry last read, and keeps an account it can't be sure of", async () => {
	const unread = new Error("backend unreachable");
	const elsewhere = registryWith(policyOf(["acc-home"]));
	get.mockRejectedValue(unread);
	expect(await removeAccountFromApp(work, elsewhere, openRemoval)).toBe("removed");
	// No local backend at all: the registry reads as empty.
	useStore.setState({ accounts: [work] });
	expect(await removeAccountFromApp(work, [], openRemoval)).toBe("removed");

	useStore.setState({ accounts: [work] });
	const inside = registryWith(policyOf(["acc-work"]));
	get.mockRejectedValue(unread);
	expect(await removeAccountFromApp(work, inside, openRemoval)).toBe("recovery_failed");
	expect(await removeAccountFromApp(work, undefined, openRemoval)).toBe("recovery_failed");
	expect(useStore.getState().accounts).toEqual([work]);
	expect(put).not.toHaveBeenCalled();
});

it("leaves the policy alone for a login it doesn't name, or one the next sync lists again", async () => {
	const elsewhere = registryWith(policyOf(["acc-home"]));
	expect(accountInRecovery(work, elsewhere)).toBe(false);
	expect(await removeAccountFromApp(work, elsewhere, openRemoval)).toBe("removed");

	useStore.setState({ accounts: [work] });
	// The CLI registered its folder too: the login comes back, in recovery.
	const back = registryWith(policyOf(["acc-work"]), [login("acc-work"), login("codex-work")]);
	expect(accountInRecovery(work, back)).toBe(false);
	expect(await removeAccountFromApp(work, back, openRemoval)).toBe("removed");
	expect(put).not.toHaveBeenCalled();
});

it("keeps the account when the policy can't be written, and its name too", async () => {
	const registry = registryWith(policyOf(["acc-work"]));
	put.mockRejectedValueOnce(new Error("revision changed"));
	expect(await removeAccountFromApp(work, registry, openRemoval)).toBe("recovery_failed");
	expect(useStore.getState().accounts).toEqual([work]);
	expect(forget).not.toHaveBeenCalled();
	expect(queued()).toEqual([]);
	expect(openRemoval).not.toHaveBeenCalled();
});

it("keeps an account whose sign-in Dure keeps when no terminal opens to remove it", async () => {
	const agy: AccountProfile = {
		...work,
		id: "acc-agy",
		provider: "antigravity",
		dir: "/Users/me/.dure/accounts/antigravity-work",
	};
	useStore.setState({ accounts: [agy] });
	get.mockResolvedValue({ providerId: "antigravity", policy: null, profiles: [], routeAuthority: "route" });
	openRemoval.mockResolvedValue(false);
	expect(await removeAccountFromApp(agy, undefined, openRemoval)).toBe("unopened");
	expect(useStore.getState().accounts).toEqual([agy]);
	expect(forget).not.toHaveBeenCalled();
	expect(queued()).toEqual([]);
	openRemoval.mockResolvedValue(true);
	expect(await removeAccountFromApp(agy, undefined, openRemoval)).toBe("removed");
	expect(openRemoval).toHaveBeenLastCalledWith(providerAccountRemoval(agy));
	expect(useStore.getState().accounts).toEqual([]);
	expect(queued()).toEqual([{ id: "acc-agy", provider: "antigravity" }]);
});
