import { describe, expect, it } from "vitest";
import type {
	RecoveryPolicy,
	RecoveryProfile,
} from "@/lib/agents/accountRecoveryContract";
import type { AccountProfile } from "@/types";
import {
	accountChoices,
	registeredOutsideApp,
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
});

describe("registeredOutsideApp", () => {
	it("tells a CLI-registered login from an app account", () => {
		const [listed] = unlisted([profile("claude-work")]);
		expect(registeredOutsideApp(listed)).toBe(true);
		expect(registeredOutsideApp(account("acc-1", "claude-work"))).toBe(false);
		// An ID that is some other directory's name is still the app's.
		expect(registeredOutsideApp(account("claude-home", "claude-work"))).toBe(
			false,
		);
	});
});

describe("accountChoices", () => {
	it("offers one choice per login, under the app account when it lists one", () => {
		const { choices, choiceOf } = accountChoices({
			profiles: [
				profile("acc-1", "generation-1"),
				profile("claude-work", "generation-1"),
				profile("claude-home", "generation-2"),
			],
			policy: null,
			accounts: [{ ...account("acc-1", "claude-work"), name: "Work" }],
		});
		expect(choices).toEqual([
			{ id: "acc-1", name: "Work" },
			{ id: "claude-home", name: "claude-home" },
		]);
		expect(choiceOf("claude-work")).toBe("acc-1");
		expect(choiceOf("claude-home")).toBe("claude-home");
	});

	it("keeps the policy's ID and name for a login the app does not list", () => {
		const work = profile("claude-work", "generation-1");
		const { choices, choiceOf } = accountChoices({
			profiles: [profile("acc-gone", "generation-1"), work],
			policy: policy([{ profile: work, name: "Team" }]),
			accounts: [],
		});
		expect(choices).toEqual([{ id: "claude-work", name: "Team" }]);
		expect(choiceOf("acc-gone")).toBe("claude-work");
	});

	it("offers app accounts the backend has not registered yet", () => {
		const { choices } = accountChoices({
			profiles: [],
			policy: null,
			accounts: [account("acc-new", "claude-new")],
		});
		expect(choices).toEqual([{ id: "acc-new", name: "acc-new" }]);
	});
});
