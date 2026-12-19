import { describe, expect, it } from "vitest";
import type { RecoveryProfile } from "@/lib/agents/accountRecoveryContract";
import {
	appAccountChoices,
	appAccountReadings,
} from "@/lib/agents/agentAccountChoices";
import type { BackendLoginRegistry } from "@/lib/agents/backendLoginRegistry";
import type { RegisteredLoginReading } from "@/lib/usage/registeredLoginUsage";
import type { AccountProfile } from "@/types";

const ROOT = "/home/me/.dure/accounts";

const profile = (
	referenceId: string,
	credentialGeneration: string,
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

const signedOut: RegisteredLoginReading = { signedIn: false, usage: null };

const registry = (
	profiles: RecoveryProfile[],
	logins: BackendLoginRegistry["logins"],
): BackendLoginRegistry => ({ profiles, policy: null, logins });

describe("appAccountReadings", () => {
	it("gives each of this computer's accounts what the backend observed of its login", () => {
		const readings = appAccountReadings(
			"claude",
			registry(
				[profile("acc-1", "generation-1"), profile("claude-home", "generation-2")],
				new Map([["generation-1", signedOut]]),
			),
			[
				account("acc-1", "claude-work"),
				// Registered from the CLI under its directory's name only.
				account("acc-2", "claude-home"),
				// Not registered on the backend yet.
				account("acc-3", "claude-new"),
				account("acc-4", "codex-work", "codex"),
			],
		);
		expect(readings).toEqual(
			new Map([
				["acc-1", signedOut],
				["acc-2", { signedIn: null, usage: null }],
			]),
		);
	});

	it("says nothing from a registry read without observing", () => {
		expect(
			appAccountReadings(
				"claude",
				registry([profile("acc-1", "generation-1")], null),
				[account("acc-1", "claude-work")],
			).size,
		).toBe(0);
	});
});

describe("appAccountChoices", () => {
	const accounts = [account("acc-1", "claude-work"), account("acc-2", "claude-home")];

	it("offers each account under its own ID, with its login's reading when one was observed", () => {
		const { choices, choiceOf } = appAccountChoices(
			"claude",
			accounts,
			registry(
				[profile("claude-work", "generation-1")],
				new Map([["generation-1", signedOut]]),
			),
		);
		expect(choices).toEqual([
			{ ...accounts[0], reading: signedOut },
			accounts[1],
		]);
		expect(choiceOf("acc-1")).toBe("acc-1");
	});

	it("offers the accounts alone without a registry", () => {
		expect(appAccountChoices("claude", accounts).choices).toEqual(accounts);
	});
});
