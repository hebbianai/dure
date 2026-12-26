import { describe, expect, it } from "vitest";
import type { RecoveryProfile } from "@/lib/agents/accountRecoveryContract";
import {
	agentLoginBackendProfileId,
	agentUsesBackendLogins,
	appAccountChoices,
	appAccountReadings,
	loginLabel,
} from "@/lib/agents/agentAccountChoices";
import { t } from "@/lib/i18n";
import type { BackendLoginRegistry } from "@/lib/agents/backendLoginRegistry";
import type { RegisteredLoginReading } from "@/lib/usage/registeredLoginUsage";
import { agentFixture, managedAgentFixture, managedBindingFixture } from "@/test/agentFixtures";
import type { AccountProfile, Agent } from "@/types";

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

describe("agentUsesBackendLogins (#3901)", () => {
	const local = { id: "project-1", path: "/repo", kind: "local" as const };
	const remote = {
		id: "project-remote",
		path: "/srv/app",
		kind: "ssh" as const,
		sshHostId: "host-1",
	};
	const onHost = (backendProfileId?: string) =>
		managedAgentFixture({
			provider: "claude",
			projectId: remote.id,
			runtimeBinding: {
				...managedBindingFixture(),
				source: "ssh",
				hostId: "host-1",
				...(backendProfileId ? { backendProfileId } : {}),
			} as Agent["runtimeBinding"],
		});

	it("uses the runtime host for a Run without an IDE project", () => {
		const agent = onHost("remote-box");
		const child = {
			...agent, projectId: agent.id,
			canonicalSpawn: { schemaVersion: 1 as const, operationId: "spawn", backendProfileId: "remote-box" },
		};
		expect(agentLoginBackendProfileId(child, undefined)).toBe("remote-box");
		expect(agentLoginBackendProfileId({
			...child, runtimeBinding: managedBindingFixture({ backendProfileId: "remote-box" }),
		}, undefined)).toBeUndefined();
	});

	it("is true only for an agent a remote backend runs", () => {
		expect(agentUsesBackendLogins(onHost("remote-box"), remote)).toBe(true);
		// Its project names another Host, so no route to its backend is known.
		expect(
			agentUsesBackendLogins(onHost("remote-box"), {
				...remote,
				sshHostId: "host-2",
			}),
		).toBe(true);
		// This computer's own agent.
		expect(
			agentUsesBackendLogins(
				managedAgentFixture({ provider: "claude", projectId: local.id }),
				local,
			),
		).toBe(false);
		// One the app drives over a Host's Hmux: its logins are copies of
		// this computer's accounts, under their folders' names.
		expect(agentUsesBackendLogins(onHost(), remote)).toBe(false);
	});
});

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

describe("appAccountChoices and a login that goes by its folder's name (#3901)", () => {
	it("takes an ID that names an account's folder for that account, and never another provider's", () => {
		const { choiceOf } = appAccountChoices("claude", [
			account("acc-1", "claude-work"),
			account("acc-2", "codex-work", "codex"),
		]);
		expect(choiceOf("acc-1")).toBe("acc-1");
		expect(choiceOf("claude-work")).toBe("acc-1");
		expect(choiceOf("codex-work")).toBe("codex-work");
		// A login no account lists stays itself: it is not the default.
		expect(choiceOf("claude-team")).toBe("claude-team");
	});

	it("keeps the ID where two of the provider's accounts have folders of that name", () => {
		const twice: AccountProfile[] = [
			account("acc-1", "claude-work"),
			{ id: "acc-3", provider: "claude", name: "acc-3", dir: "/backup/accounts/claude-work" },
			// Another provider's folder of the same name does not make it two.
			{ id: "acc-4", provider: "codex", name: "acc-4", dir: "/elsewhere/claude-home" },
			account("acc-5", "claude-home"),
		];
		const { choiceOf } = appAccountChoices("claude", twice);
		expect(choiceOf("claude-work")).toBe("claude-work");
		expect(choiceOf("claude-home")).toBe("acc-5");
	});
});

describe("loginLabel (#3901)", () => {
	const work: AccountProfile = { ...account("acc-1", "claude-work"), name: "Work" };

	it("names this computer's account by its label, found by its ID or by the folder the ID names", () => {
		expect(loginLabel("claude", "acc-1", [work])).toBe("Work");
		// A login registered from the CLI goes by its folder's name: the
		// account that uses the folder names it, never the folder.
		expect(loginLabel("claude", "claude-work", [work])).toBe("Work");
		// Another provider's login under the same ID is another login.
		expect(loginLabel("codex", "acc-1", [work])).toBe(t("agents.account.unnamedLogin"));
	});

	it("names a login no account lists by what its registration says (team for claude-team), never by its bare ID", () => {
		expect(loginLabel("claude", "claude-team", [work])).toBe("team");
		expect(loginLabel("claude", "0f3a9c", [work])).toBe(t("agents.account.unnamedLogin"));
	});

	it("names a remote backend's login as that backend does, once its logins are read", () => {
		const remote: BackendLoginRegistry = {
			...registry([profile("claude-team", "generation-9")], null),
			names: new Map([["generation-9", "Team"]]),
		};
		expect(loginLabel("claude", "claude-team", [], remote)).toBe("Team");
		// A login that backend doesn't list reads as before its logins were read.
		expect(loginLabel("claude", "claude-other", [], remote)).toBe("other");
	});
});

describe("the backend whose logins an agent's account moves take", () => {
	const chat = (backendProfileId: string) =>
		agentFixture({
			interactionProfile: {
				schemaVersion: 1,
				kind: "structured_protocol",
				backendProfileId,
				interactionSessionId: "interaction-1",
			},
		});
	const project = { id: "project-1", kind: "local" as const, name: "A", path: "/repo", isRepo: true };

	it("is none for a project on this computer, whatever its backend profile is called", () => {
		expect(agentLoginBackendProfileId(chat("this-mac"), project)).toBeUndefined();
	});

	it("is the one a Chat without a project names, unless that is this computer's", () => {
		expect(agentLoginBackendProfileId(chat("ssh-dev"), undefined)).toBe("ssh-dev");
		expect(agentLoginBackendProfileId(chat("local"), undefined)).toBeUndefined();
	});

	it("is the one an SSH Terminal without a project records, never one on this computer", () => {
		const remote = managedAgentFixture({
			runtimeBinding: {
				schemaVersion: 1,
				runtime: "hmux_managed_v1",
				source: "ssh",
				hostId: "host-1",
				sessionId: "session-1",
				workspaceId: "workspace-1",
				createIdempotencyKey: "create-1",
				commandBridgeNonce: "bridge-1",
				backendProfileId: "ssh-dev",
			},
		});
		expect(agentLoginBackendProfileId(remote, undefined)).toBe("ssh-dev");
		for (const backendProfileId of [undefined, "local", "this-mac"]) {
			const local = managedAgentFixture({
				runtimeBinding: managedBindingFixture({ backendProfileId }),
			});
			expect(agentLoginBackendProfileId(local, undefined)).toBeUndefined();
		}
	});
});
