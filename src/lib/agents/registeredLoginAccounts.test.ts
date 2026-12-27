import { describe, expect, it } from "vitest";
import type {
	RecoveryPolicy,
	RecoveryProfile,
} from "@/lib/agents/accountRecoveryContract";
import type { AccountProfile } from "@/types";
import type { RegisteredLoginReading } from "@/lib/usage/registeredLoginUsage";
import {
	accountChoices,
	accountNameSync,
	accountOfLoginId,
	registeredLoginProfile,
	registryKeeps,
	unlistedLoginAccounts,
} from "./registeredLoginAccounts";

const ROOT = "/home/me/.dure/accounts";

const profile = (
	referenceId: string,
	credentialGeneration = `generation-${referenceId}`,
	providerId = "claude",
): RecoveryProfile => ({
	schemaVersion: 1,
	providerId,
	referenceId,
	credentialGeneration,
});

const account = (
	id: string,
	directory: string,
	provider: AccountProfile["provider"] = "claude",
): AccountProfile => ({ id, provider, name: id, dir: `${ROOT}/${directory}` });

const policy = (
	accounts: { profile: RecoveryProfile; name: string }[],
): RecoveryPolicy => ({
	schemaVersion: 1,
	providerId: "claude",
	revision: 1,
	enabled: true,
	accounts,
	continueAfterReset: false,
	groups: [],
	activatedAtMs: null,
	updatedAtMs: 0,
});

const unlisted = (
	profiles: RecoveryProfile[],
	accounts: AccountProfile[] = [],
	recoveryPolicy: RecoveryPolicy | null = null,
) =>
	unlistedLoginAccounts({
		provider: "claude",
		profiles,
		policy: recoveryPolicy,
		accounts,
		accountsRoot: ROOT,
	});

describe("accountOfLoginId (#3901)", () => {
	const work = { id: "acc-1", name: "Work", dir: "/home/me/.dure/accounts/claude-work" };
	const spare = { id: "acc-2", name: "Spare", dir: "/other/root/claude-spare/" };

	it("finds the account with the ID, else the one whose folder the ID names", () => {
		expect(accountOfLoginId([work, spare], "acc-2")).toBe(spare);
		// A login registered from the CLI goes by its folder's name, whichever
		// root the path was written under.
		expect(accountOfLoginId([work, spare], "claude-work")).toBe(work);
		expect(accountOfLoginId([work, spare], "claude-spare")).toBe(spare);
		expect(accountOfLoginId([work, spare], "claude-team")).toBeUndefined();
	});

	it("takes the account with the ID before one whose folder has that name", () => {
		const listedByFolder = { id: "claude-work", name: "From the CLI", dir: "/x/claude-cli" };
		expect(accountOfLoginId([work, listedByFolder], "claude-work")).toBe(listedByFolder);
	});

	it("matches the folder's whole name only: a near miss names no account", () => {
		for (const near of ["claude-wor", "claude-work2", "Claude-Work", "work", "accounts/claude-work", "Work"]) {
			expect(accountOfLoginId([work, spare], near)).toBeUndefined();
		}
	});

	it("names neither of two accounts whose folders have one name in different places", () => {
		const elsewhere = { id: "acc-3", name: "Old work", dir: "/backup/accounts/claude-work" };
		expect(accountOfLoginId([work, elsewhere], "claude-work")).toBeUndefined();
		// Each is still found by its own ID.
		expect(accountOfLoginId([work, elsewhere], "acc-3")).toBe(elsewhere);
	});

	it("reads the folder's name from a Windows path (#3930)", () => {
		const windows = { id: "acc-4", dir: "C:\\Users\\me\\.dure\\accounts\\claude-work" };
		expect(accountOfLoginId([windows], "claude-work")).toBe(windows);
	});

	it("finds none by folder among accounts given without theirs", () => {
		expect(accountOfLoginId([{ id: "acc-1", name: "Work" }], "claude-work")).toBeUndefined();
	});
});

describe("unlistedLoginAccounts", () => {
	it("lists a login the CLI registered under its directory's name", () => {
		expect(unlisted([profile("claude-work")])).toEqual([
			{
				id: "claude-work",
				provider: "claude",
				name: "work",
				dir: `${ROOT}/claude-work`,
			},
		]);
	});

	it("adds nothing for a login the app already lists under one of its IDs", () => {
		// The CLI registered the directory an app account had registered first.
		const profiles = [
			profile("acc-1", "generation-1"),
			profile("claude-work", "generation-1"),
		];
		expect(unlisted(profiles, [account("acc-1", "claude-work")])).toEqual([]);
	});

	it("adds nothing for a directory an app account uses before it registers it", () => {
		expect(
			unlisted([profile("claude-work")], [account("acc-1", "claude-work")]),
		).toEqual([]);
	});

	it("leaves out a login it cannot locate on this computer", () => {
		// Another app's account ID names no directory.
		expect(unlisted([profile("acc-other")])).toEqual([]);
		// Another provider's directory is not this provider's login.
		expect(unlisted([profile("codex-work")])).toEqual([]);
	});

	it("lists one entry per login", () => {
		const profiles = [
			profile("claude-work", "generation-1"),
			profile("acc-removed", "generation-1"),
			profile("claude-home", "generation-2"),
		];
		expect(unlisted(profiles).map(({ id }) => id)).toEqual([
			"claude-work",
			"claude-home",
		]);
	});

	it("keeps another provider's logins out", () => {
		expect(
			unlisted([profile("claude-work", "generation-1", "codex")]),
		).toEqual([]);
		expect(
			unlisted([profile("claude-work")], [account("claude-work", "claude-work", "codex")]),
		).toHaveLength(1);
	});

	it("takes the name the recovery policy gives the login", () => {
		const work = profile("claude-work");
		expect(
			unlisted([work], [], policy([{ profile: work, name: " Team " }])).map(
				({ name }) => name,
			),
		).toEqual(["Team"]);
	});

	it("takes the name its backend keeps before the recovery policy's (#2659)", () => {
		const work = profile("claude-work");
		expect(
			unlistedLoginAccounts({
				provider: "claude",
				profiles: [work, profile("claude-home")],
				policy: policy([{ profile: work, name: "Team" }]),
				names: new Map([["generation-claude-work", "Office"]]),
				accounts: [],
				accountsRoot: ROOT,
			}).map(({ name }) => name),
		).toEqual(["Office", "home"]);
	});
});

describe("registryKeeps", () => {
	const [cli] = unlisted([profile("claude-cli")]);
	const listing = (...ids: string[]) => [
		{ providerId: "claude", profiles: ids.map((id) => profile(id)) },
	];

	it("keeps a CLI-registered login the registry still lists", () => {
		expect(registryKeeps(cli, listing("claude-cli"))).toBe(true);
		// Not read yet, or the backend could not answer: it may still list it.
		expect(registryKeeps(cli, undefined)).toBe(true);
		expect(registryKeeps(cli, [])).toBe(true);
	});

	it("lets the app remove a login the registry no longer lists", () => {
		expect(registryKeeps(cli, listing("claude-other"))).toBe(false);
	});

	it("never keeps an app account", () => {
		expect(registryKeeps(account("acc-1", "claude-work"), listing("acc-1"))).toBe(
			false,
		);
		// An ID that is some other directory's name is still the app's.
		expect(
			registryKeeps(account("claude-home", "claude-work"), listing("claude-home")),
		).toBe(false);
	});
});

const choices = (
	profiles: RecoveryProfile[],
	recoveryPolicy: RecoveryPolicy | null,
	accounts: AccountProfile[],
) =>
	accountChoices({
		provider: "claude",
		profiles,
		policy: recoveryPolicy,
		accounts,
	});

describe("accountChoices", () => {
	it("offers one choice per login, under the app account when it lists one", () => {
		const { choices: listed, choiceOf } = choices(
			[
				profile("acc-1", "generation-1"),
				profile("claude-work", "generation-1"),
				profile("claude-home", "generation-2"),
			],
			null,
			[{ ...account("acc-1", "claude-work"), name: "Work" }],
		);
		expect(listed).toEqual([
			{ id: "acc-1", name: "Work" },
			{ id: "claude-home", name: "home" },
		]);
		expect(choiceOf("claude-work")).toBe("acc-1");
		expect(choiceOf("claude-home")).toBe("claude-home");
	});

	it("keeps the ID the policy names, so its recovery groups still match", () => {
		const work = profile("claude-work", "generation-1");
		const { choices: listed, choiceOf } = choices(
			[profile("acc-1", "generation-1"), work],
			policy([{ profile: work, name: "Team" }]),
			[{ ...account("acc-1", "claude-work"), name: "Work" }],
		);
		expect(listed).toEqual([{ id: "claude-work", name: "Work" }]);
		expect(choiceOf("acc-1")).toBe("claude-work");
	});

	it("keeps the policy's ID and name for a login the app does not list", () => {
		const work = profile("claude-work", "generation-1");
		const { choices: listed, choiceOf } = choices(
			[profile("acc-gone", "generation-1"), work],
			policy([{ profile: work, name: "Team" }]),
			[],
		);
		expect(listed).toEqual([{ id: "claude-work", name: "Team" }]);
		expect(choiceOf("acc-gone")).toBe("claude-work");
	});

	it("offers a login under the ID naming its directory before another app's ID", () => {
		const { choices: listed } = choices(
			[profile("acc-other", "generation-1"), profile("claude-work", "generation-1")],
			null,
			[],
		);
		expect(listed).toEqual([{ id: "claude-work", name: "work" }]);
	});

	it("is one choice for an app account whose directory the CLI registered", () => {
		// The app account has not launched, so only the CLI registered the folder.
		const { choices: listed, choiceOf } = choices(
			[profile("claude-work")],
			null,
			[{ ...account("acc-1", "claude-work"), name: "Work" }],
		);
		expect(listed).toEqual([{ id: "claude-work", name: "Work" }]);
		expect(choiceOf("acc-1")).toBe("claude-work");
	});

	it("offers an ID once when the policy names it under a replaced generation", () => {
		const { choices: listed } = choices(
			[profile("claude-work", "generation-2")],
			policy([
				{ profile: profile("claude-work", "generation-1"), name: "Work" },
			]),
			[],
		);
		expect(listed).toEqual([{ id: "claude-work", name: "Work" }]);
	});

	it("offers app accounts the backend has not registered yet, of its provider only", () => {
		const { choices: listed } = choices(
			[profile("codex-work", "generation-1", "codex")],
			null,
			[account("acc-new", "claude-new"), account("acc-codex", "codex-work", "codex")],
		);
		expect(listed).toEqual([{ id: "acc-new", name: "acc-new" }]);
	});

	it("marks a login nothing names as unnamed, keeping its ID as its name for the policy", () => {
		const { choices: listed } = choices([profile("acc-Hzk7")], null, []);
		expect(listed).toEqual([{ id: "acc-Hzk7", name: "acc-Hzk7", unnamed: true }]);
	});

	it("carries what the backend observed of each login, one reading per login", () => {
		const reading: RegisteredLoginReading = { signedIn: false, usage: null };
		const { choices: listed } = accountChoices({
			provider: "claude",
			profiles: [
				profile("acc-1", "generation-1"),
				profile("claude-work", "generation-1"),
				profile("claude-home", "generation-2"),
			],
			policy: null,
			accounts: [],
			readings: new Map([["generation-1", reading]]),
		});
		// A login the backend served nothing for is known to be unobserved.
		expect(listed).toEqual([
			{ id: "claude-work", name: "work", reading },
			{
				id: "claude-home",
				name: "home",
				reading: { signedIn: null, usage: null },
			},
		]);
	});
});

describe("names a backend keeps (#2659)", () => {
	it("name a login before its app account and its recovery policy", () => {
		const work = profile("claude-work", "generation-1");
		const { choices: listed } = accountChoices({
			provider: "claude",
			profiles: [profile("acc-1", "generation-1"), work, profile("claude-home", "generation-2")],
			policy: policy([{ profile: work, name: "Team" }]),
			accounts: [{ ...account("acc-1", "claude-work"), name: "Work" }],
			names: new Map([["generation-1", "Office"]]),
		});
		expect(listed).toEqual([
			{ id: "claude-work", name: "Office" },
			{ id: "claude-home", name: "home" },
		]);
	});

	it("are taken by the accounts whose logins they name, and an unnamed login takes its account's name once", () => {
		const accounts = [
			{ ...account("acc-1", "claude-work"), name: "Work" },
			{ ...account("acc-2", "claude-home"), name: "Home" },
			{ ...account("acc-3", "claude-same"), name: "Same" },
			{ ...account("acc-4", "claude-new"), name: "New" },
			{ ...account("acc-5", "codex-work", "codex"), name: "Codex" },
		];
		const { adopt, handOver } = accountNameSync({
			provider: "claude",
			// acc-2 is registered under its directory's name, as the CLI does;
			// acc-4 is not registered at all.
			profiles: [
				profile("acc-1", "generation-1"),
				profile("claude-home", "generation-2"),
				profile("acc-3", "generation-3"),
				profile("acc-5", "generation-5", "codex"),
			],
			names: new Map([
				["generation-1", "Office"],
				["generation-3", "Same"],
				["generation-5", "Elsewhere"],
			]),
			accounts,
		});
		expect([...adopt]).toEqual([["acc-1", "Office"]]);
		expect(handOver).toEqual([{ account: accounts[1], referenceId: "claude-home" }]);
	});

	it("hand over no name the app made up for a login the CLI registered", () => {
		const madeUp = { ...account("claude-cli", "claude-cli"), name: "cli" };
		const given = { ...account("claude-team", "claude-team"), name: "Team" };
		const { handOver } = accountNameSync({
			provider: "claude",
			profiles: [profile("claude-cli"), profile("claude-team")],
			names: new Map(),
			accounts: [madeUp, given],
		});
		expect(handOver).toEqual([{ account: given, referenceId: "claude-team" }]);
	});
});

describe("registeredLoginProfile", () => {
	it("runs on the login under its registered ID and current generation", () => {
		expect(
			registeredLoginProfile(
				[profile("claude-work", "generation-3"), profile("claude-home")],
				"claude-work",
			),
		).toEqual({
			kind: "credential_reference",
			reference_id: "claude-work",
			credential_generation: "generation-3",
		});
	});

	it("finds nothing for an ID the backend did not register", () => {
		expect(registeredLoginProfile([profile("claude-work")], "acc-1")).toBe(
			undefined,
		);
	});
});
