import { beforeEach, describe, expect, it } from "vitest";
import { addAgent } from "@/lib/agents/agentRegistration";
import {
	AgentLaunchCredentialUnavailableError,
	agentAccountLabel,
	agentAccountName,
	agentCredentialReferenceId,
	credentialAccountName,
	initialAgentLaunchAccountId,
	pendingAccountSwitch,
	resolveAgentLaunchCredential,
} from "@/lib/agents/agentLaunchCredential";
import { t } from "@/lib/i18n";
import { useStore } from "@/store";
import { managedBindingFixture } from "@/test/agentFixtures";
import type { AccountProfile, Agent, Project } from "@/types";

const project: Project = {
	id: "project-local",
	name: "repo",
	path: "/repo",
	kind: "local",
	isRepo: true,
};

const codexWork: AccountProfile = {
	id: "account-codex-work",
	provider: "codex",
	name: "Work",
	dir: "/accounts/codex-work",
};

const claudePersonal: AccountProfile = {
	id: "account-claude-personal",
	provider: "claude",
	name: "Personal",
	dir: "/accounts/claude-personal",
};

describe("agent runtime credential authority", () => {
	it("prefers the committed execution profile over compatibility fields", () => {
		expect(
			agentCredentialReferenceId({
				executionProfile: {
					kind: "credential_reference",
					reference_id: codexWork.id,
					credential_generation: "generation-1",
				},
				credentialId: "stale-credential",
				accountId: "stale-account",
			}),
		).toBe(codexWork.id);
	});

	it("lets an explicit provider default override stale compatibility fields", () => {
		expect(
			agentCredentialReferenceId({
				executionProfile: { kind: "provider_default" },
				credentialId: codexWork.id,
			}),
		).toBeUndefined();
	});

	it("recovers the managed binding credential for a pre-profile pane", () => {
		expect(
			agentCredentialReferenceId({
				runtimeBinding: {
					schemaVersion: 1,
					runtime: "hmux_managed_v1",
					source: "local",
					hostId: "local",
					sessionId: "session-1",
					workspaceId: "workspace-1",
					credentialId: codexWork.id,
				},
			}),
		).toBe(codexWork.id);
	});
});

describe("agentAccountName", () => {
	const accounts = [{ id: "acc-work", name: "Work" }];
	const on = (reference_id: string) =>
		agentAccountName(
			{
				executionProfile: {
					kind: "credential_reference",
					reference_id,
					credential_generation: null,
				},
			},
			accounts,
			false,
		);

	it("names a listed account, and one this app does not list by its ID", () => {
		expect(on("acc-work")).toBe("Work");
		// Never the provider's own login, which is another account.
		expect(on("claude-team")).toBe("claude-team");
		expect(
			agentAccountName(
				{ executionProfile: { kind: "provider_default" } },
				accounts,
				false,
			),
		).toBeUndefined();
	});
});

describe("a login that goes by its folder's name (#3901)", () => {
	const accounts = [
		{ id: "acc-work", name: "Work", dir: "/home/me/.dure/accounts/claude-work" },
	];

	const on = (reference_id: string) => ({
		executionProfile: {
			kind: "credential_reference" as const,
			reference_id,
			credential_generation: null,
		},
	});

	it("is named as the account that uses the folder, for an agent on this computer's logins", () => {
		expect(agentAccountName(on("claude-work"), accounts, false)).toBe("Work");
	});

	it("keeps its ID on a remote backend, whose folders are its own", () => {
		// That backend's "claude-work" is no account of this computer's for
		// having its folder's name.
		expect(agentAccountName(on("claude-work"), accounts, true)).toBe(
			"claude-work",
		);
		// The account with that very ID is named there, as before.
		expect(agentAccountName(on("acc-work"), accounts, true)).toBe("Work");
	});

	it("goes by its ID where only a reference is known: nothing says whose folder it names", () => {
		expect(credentialAccountName("claude-work", accounts)).toBe("claude-work");
		expect(credentialAccountName("acc-work", accounts)).toBe("Work");
	});
});

describe("agentAccountLabel (#3901)", () => {
	const label = (id: string) => (id === "acc-work" ? "Work" : id);

	it("names the login an agent runs on by its label, and its provider's own as Default", () => {
		expect(agentAccountLabel({ credentialId: "acc-work" }, label)).toBe("Work");
		expect(
			agentAccountLabel({ executionProfile: { kind: "provider_default" } }, label),
		).toBe(t("common.default"));
	});

	it("names none for an agent that recorded neither: unknown is not the default", () => {
		expect(agentAccountLabel({}, label)).toBeUndefined();
	});
});

describe("pendingAccountSwitch", () => {
	const queued = (patch: object, managed = true) =>
		pendingAccountSwitch({
			runtimeBinding: managed ? managedBindingFixture() : undefined,
			pendingCredentialSwitch: {
				targetCredentialId: "acc-spare",
				sourceCredentialId: "acc-work",
				...patch,
			} as Agent["pendingCredentialSwitch"],
		});

	it("is the queued switch of a managed agent, also one that brings launch settings", () => {
		expect(queued({})?.targetCredentialId).toBe("acc-spare");
		expect(queued({ targetLaunchSelection: {} })?.targetCredentialId).toBe("acc-spare");
		expect(queued({ targetCredentialId: null })?.targetCredentialId).toBeNull();
	});

	it("is none for a launch-settings change that keeps the account, or off a managed session", () => {
		expect(queued({ targetCredentialId: "acc-work", targetLaunchSelection: {} })).toBeUndefined();
		expect(queued({}, false)).toBeUndefined();
		expect(pendingAccountSwitch({ runtimeBinding: managedBindingFixture() })).toBeUndefined();
	});
});

describe("resolveAgentLaunchCredential", () => {
	it("pins a clean user's provider default without inventing a credential id", () => {
		expect(
			resolveAgentLaunchCredential({
				provider: "codex",
				accounts: [],
			}),
		).toEqual({ accountId: null });
	});

	it("snapshots a valid active account for callers without an explicit choice", () => {
		expect(
			resolveAgentLaunchCredential({
				provider: "codex",
				activeAccountId: codexWork.id,
				accounts: [codexWork],
			}),
		).toEqual({
			accountId: codexWork.id,
			credentialId: codexWork.id,
			account: codexWork,
		});
	});

	it("lets an explicit provider default override the active profile", () => {
		expect(
			resolveAgentLaunchCredential({
				provider: "codex",
				requestedAccountId: null,
				activeAccountId: codexWork.id,
				accounts: [codexWork],
			}),
		).toEqual({ accountId: null });
	});

	it("rejects stale and cross-provider references before launch", () => {
		for (const accountId of ["missing", claudePersonal.id]) {
			expect(() =>
				resolveAgentLaunchCredential({
					provider: "codex",
					requestedAccountId: accountId,
					accounts: [claudePersonal],
				}),
			).toThrow(AgentLaunchCredentialUnavailableError);
		}
	});

	it("does not expose an account selector for runtime-default providers", () => {
		expect(
			initialAgentLaunchAccountId("gemini", [codexWork], codexWork.id),
		).toBeNull();
		expect(
			resolveAgentLaunchCredential({
				provider: "gemini",
				requestedAccountId: null,
				accounts: [codexWork],
			}),
		).toEqual({});
	});
});

describe("addAgent initial credential binding", () => {
	beforeEach(() => {
		useStore.setState({
			projects: [project],
			agents: [],
			accounts: [codexWork, claudePersonal],
			activeAccounts: { codex: codexWork.id },
		});
	});

	it("copies an explicit profile to the Agent and managed binding atomically", async () => {
		const agent = await addAgent({
			projectId: project.id,
			name: "codex-selected",
			provider: "codex",
			useWorktree: false,
			accountId: codexWork.id,
		});

		expect(agent).toMatchObject({
			accountId: codexWork.id,
			credentialId: codexWork.id,
			runtimeBinding: {
				runtime: "hmux_managed_v1",
				credentialId: codexWork.id,
			},
		});
		expect(agent.runtimeBinding).not.toHaveProperty("credentialGeneration");
	});

	it("pins the explicit default even when another account is globally active", async () => {
		const agent = await addAgent({
			projectId: project.id,
			name: "codex-default",
			provider: "codex",
			useWorktree: false,
			accountId: null,
		});

		expect(agent.accountId).toBeNull();
		expect(agent).not.toHaveProperty("credentialId");
		expect(agent.runtimeBinding).not.toHaveProperty("credentialId");
	});

	it("fails before registration when a selected account no longer exists", async () => {
		await expect(
			addAgent({
				projectId: project.id,
				name: "codex-missing",
				provider: "codex",
				useWorktree: false,
				accountId: "account-gone",
			}),
		).rejects.toBeInstanceOf(AgentLaunchCredentialUnavailableError);
		expect(useStore.getState().agents).toEqual([]);
	});
});

describe("addAgent runtime binding", () => {
	it("starts an SSH-project agent on the remote managed runtime", async () => {
		useStore.setState({
			projects: [
				{
					id: "project-ssh",
					name: "remote-repo",
					path: "/srv/repo",
					kind: "ssh",
					sshHostId: "host-1",
					isRepo: true,
				},
			],
			agents: [],
			accounts: [],
			activeAccounts: {},
		});

		const agent = await addAgent({
			projectId: "project-ssh",
			name: "feature",
			provider: "codex",
			useWorktree: false,
		});

		expect(agent.runtimeBinding).toMatchObject({
			runtime: "hmux_managed_v1",
			source: "ssh",
			hostId: "host-1",
			workspaceId: "project-ssh",
			createIdempotencyKey: agent.id,
			commandBridgeNonce: `bridge_${agent.id}`,
		});
	});
});
