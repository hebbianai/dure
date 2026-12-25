import { beforeEach, describe, expect, it, vi } from "vitest";
import {
	type AgentRuntimeCredentialPreparation,
	type AgentRuntimeCredentialPreparationInput,
	createAgentRuntimeCredentialPreparation,
	resolveAgentRuntimeCredentialPreparation,
} from "@/lib/agents/agentRuntimeCredentialSwitch";
import type { AgentExecutionProfileV1 } from "@/lib/agents/chat/agentConversationContract";
import { assertDureBackendRouteAuthority } from "@/lib/ipc/dureBackend";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { registerDureProviderCredentialProfile } from "@/lib/ipc/dureProviderCredentialProfile";
import { agentFixture } from "@/test/agentFixtures";
import type { AccountProfile, SshHostConfig } from "@/types";

const registry = vi.hoisted(() => ({
	client: vi.fn(),
	get: vi.fn(),
}));

vi.mock("@/lib/ipc/dureAccountRecovery", () => ({
	createAccountRecoveryClient: (profileId: string) => {
		registry.client(profileId);
		return { get: registry.get };
	},
}));

beforeEach(() => {
	registry.client.mockReset();
	registry.get.mockReset();
});

const account: AccountProfile = {
	id: "account-b",
	provider: "claude",
	name: "Claude B",
	dir: "/profiles/claude-account-b",
};

const remoteHost: SshHostConfig = {
	id: "ssh-host-1",
	name: "Remote",
	host: "example.test",
	port: 22,
	user: "developer",
	auth: "auto",
};

function routeAuthority(
	profileId = "local",
	host: SshHostConfig = remoteHost,
): DureBackendRouteAuthorityV1 {
	return {
		schemaVersion: 1,
		profileId,
		revision: `sha256:${"a".repeat(64)}`,
		backend: { id: "backend-1", generation: "generation-1" },
		target:
			profileId === "local"
				? { source: "local", hostId: "local" }
				: {
						source: "ssh",
						hostId: profileId,
						remote: {
							host: host.host,
							port: host.port,
							user: host.user,
						},
					},
	};
}

function preparationLease(
	authority: DureBackendRouteAuthorityV1,
	assertRouteAuthority: () => Promise<void> = vi.fn(async () => {}),
	checkpoint: () => void = vi.fn(),
) {
	return {
		routeAuthority: authority,
		checkpoint,
		assertRouteAuthority,
	};
}

type CredentialPreparationDependencies = NonNullable<
	Parameters<typeof createAgentRuntimeCredentialPreparation>[1]
>;

function credentialDependencies(
	register: CredentialPreparationDependencies["register"],
): CredentialPreparationDependencies {
	return { register };
}

type PreparedCredentialTransition = (
	agentId: string,
	backendProfileId: string,
	prepare: AgentRuntimeCredentialPreparation,
) => Promise<void>;

async function exerciseCredentialPreparation(
	input: AgentRuntimeCredentialPreparationInput & { agentId: string },
	transition: PreparedCredentialTransition,
	dependencies: CredentialPreparationDependencies,
) {
	await transition(
		input.agentId,
		input.backendProfileId,
		createAgentRuntimeCredentialPreparation(input, dependencies),
	);
}

describe("agent runtime credential switch", () => {
	it.each(["claude", "codex"] as const)(
		"registers %s on its exact route without a separate route query",
		async (provider) => {
			const authority = routeAuthority();
			const invoke = vi.fn(async (command: string) =>
				command === "dure_backend_route_assert"
					? authority
					: {
							schemaVersion: 1,
							backendId: authority.backend.id,
							backendGeneration: authority.backend.generation,
							routeAuthority: authority,
							result: {
								schemaVersion: 1,
								profile: {
									schemaVersion: 1,
									providerId: provider,
									referenceId: account.id,
									credentialGeneration: "credential-b-9",
								},
							},
						},
			);
			const prepare = createAgentRuntimeCredentialPreparation(
				{
					provider,
					backendProfileId: "local",
					account: { ...account, provider, dir: `/profiles/${provider}-work` },
				},
				credentialDependencies(
					(request, options) =>
						registerDureProviderCredentialProfile(request, {
							...options,
							invokeCommand: invoke,
						}),
				),
			);

			await expect(
				prepare(
					preparationLease(authority, async () => {
						await assertDureBackendRouteAuthority(authority, invoke);
					}),
				),
			).resolves.toEqual({
				kind: "credential_reference",
				reference_id: account.id,
				credential_generation: "credential-b-9",
			});
			expect(invoke.mock.calls.map(([command]) => command)).toEqual([
				"dure_backend_request",
			]);
			expect(invoke).toHaveBeenCalledWith("dure_backend_request", {
				route: { kind: "exact", authority },
				operation: "provider_credential_profile.register",
				body: {
					schemaVersion: 1,
					providerId: provider,
					referenceId: account.id,
					profileDirectoryName: `${provider}-work`,
				},
			});
		},
	);

	it("does not transition when registration rejects the captured route", async () => {
		const authority = routeAuthority();
		const invoke = vi.fn().mockRejectedValue({
			code: "backend_transport_authority_changed",
			message: "the backend route changed",
		});
		const runtimeTransition = vi.fn();
		const prepare = createAgentRuntimeCredentialPreparation(
			{
				provider: "claude",
				backendProfileId: "local",
				account,
			},
			credentialDependencies(
				(request, options) =>
					registerDureProviderCredentialProfile(request, {
						...options,
						invokeCommand: invoke,
					}),
			),
		);

		await expect(
			prepare(preparationLease(authority)).then(runtimeTransition),
		).rejects.toMatchObject({ code: "backend_transport_authority_changed" });
		expect(invoke).toHaveBeenCalledOnce();
		expect(invoke).toHaveBeenCalledWith(
			"dure_backend_request",
			expect.objectContaining({ route: { kind: "exact", authority } }),
		);
		expect(runtimeTransition).not.toHaveBeenCalled();
	});

	it("registers one exact local generation before requesting replacement", async () => {
		const authority = routeAuthority();
		const register = vi.fn().mockResolvedValue({
			kind: "credential_reference",
			reference_id: "account-b",
			credential_generation: "credential-b-9",
		});
		const runtimeTransition = vi.fn().mockResolvedValue(undefined);
		const transition: PreparedCredentialTransition = vi.fn(
			async (agentId, backendProfileId, prepare) => {
				expect(prepare.targetCredentialId).toBe(account.id);
				const executionProfile = await prepare(preparationLease(authority));
				await runtimeTransition(agentId, backendProfileId, executionProfile);
			},
		);

		await exerciseCredentialPreparation(
			{
				agentId: "agent-1",
				provider: "claude",
				backendProfileId: "local",
				account,
			},
			transition,
			credentialDependencies(register),
		);

		expect(register).toHaveBeenCalledWith(
			{
				providerId: "claude",
				referenceId: "account-b",
				profileDirectoryName: "claude-account-b",
			},
			{ profileId: "local", routeAuthority: authority },
		);
		expect(transition).toHaveBeenCalledWith(
			"agent-1",
			"local",
			expect.any(Function),
		);
		expect(runtimeTransition).toHaveBeenCalledWith("agent-1", "local", {
			kind: "credential_reference",
			reference_id: "account-b",
			credential_generation: "credential-b-9",
		});
	});

	it("registers a fresh generation when the same account is reselected", async () => {
		const authority = routeAuthority();
		const register = vi
			.fn()
			.mockResolvedValueOnce({
				kind: "credential_reference",
				reference_id: account.id,
				credential_generation: "credential-b-9",
			})
			.mockResolvedValueOnce({
				kind: "credential_reference",
				reference_id: account.id,
				credential_generation: "credential-b-10",
			});
		const submitted: AgentExecutionProfileV1[] = [];
		const transition: PreparedCredentialTransition = vi.fn(
			async (_agentId, _backendProfileId, prepare) => {
				submitted.push(await prepare(preparationLease(authority)));
			},
		);
		const input = {
			agentId: "agent-1",
			provider: "claude" as const,
			backendProfileId: "local",
			account,
		};

		await exerciseCredentialPreparation(
			input,
			transition,
			credentialDependencies(register),
		);
		await exerciseCredentialPreparation(
			input,
			transition,
			credentialDependencies(register),
		);

		expect(register).toHaveBeenCalledTimes(2);
		expect(submitted).toEqual([
			{
				kind: "credential_reference",
				reference_id: account.id,
				credential_generation: "credential-b-9",
			},
			{
				kind: "credential_reference",
				reference_id: account.id,
				credential_generation: "credential-b-10",
			},
		]);
	});

	it("selects provider default without registering a profile", async () => {
		const authority = routeAuthority();
		const register = vi.fn();
		const runtimeTransition = vi.fn().mockResolvedValue(undefined);
		const transition: PreparedCredentialTransition = vi.fn(
			async (agentId, backendProfileId, prepare) => {
				expect(prepare.targetCredentialId).toBeNull();
				const executionProfile = await prepare(preparationLease(authority));
				await runtimeTransition(agentId, backendProfileId, executionProfile);
			},
		);

		await exerciseCredentialPreparation(
			{
				agentId: "agent-1",
				provider: "claude",
				backendProfileId: "local",
			},
			transition,
			credentialDependencies(register),
		);

		expect(register).not.toHaveBeenCalled();
		expect(runtimeTransition).toHaveBeenCalledWith("agent-1", "local", {
			kind: "provider_default",
		});
	});

	it("stops before runtime transition when the route changes during register", async () => {
		const authority = routeAuthority();
		let current = true;
		type Registered = Awaited<
			ReturnType<CredentialPreparationDependencies["register"]>
		>;
		let finishRegister!: (value: Registered) => void;
		const register = vi.fn(
			() =>
				new Promise<Registered>((resolve) => {
					finishRegister = resolve;
				}),
		);
		const runtimeTransition = vi.fn();
		const transition: PreparedCredentialTransition = vi.fn(
			async (agentId, backendProfileId, prepare) => {
				const checkpoint = () => {
					if (!current) {
						throw new Error("client_agent_runtime_transition_conflict");
					}
				};
				const executionProfile = await prepare(
					preparationLease(authority, undefined, checkpoint),
				);
				await runtimeTransition(agentId, backendProfileId, executionProfile);
			},
		);

		const switching = exerciseCredentialPreparation(
			{ agentId: "agent-1", provider: "claude", backendProfileId: "local", account },
			transition,
			credentialDependencies(register),
		);
		await vi.waitFor(() => expect(register).toHaveBeenCalledOnce());
		current = false;
		finishRegister({
			kind: "credential_reference",
			reference_id: account.id,
			credential_generation: "credential-b-9",
		});

		await expect(switching).rejects.toThrow(
			"client_agent_runtime_transition_conflict",
		);
		expect(runtimeTransition).not.toHaveBeenCalled();
	});

	it("prepares nothing before a stale route is admitted", async () => {
		const register = vi.fn();
		const transition: PreparedCredentialTransition = vi.fn(async () => {
			throw new Error("client_agent_runtime_transition_conflict");
		});

		await expect(
			exerciseCredentialPreparation(
				{
					agentId: "agent-1",
					provider: "claude",
					backendProfileId: "local",
					account,
				},
				transition,
				credentialDependencies(register),
			),
		).rejects.toThrow("client_agent_runtime_transition_conflict");

		expect(transition).toHaveBeenCalledOnce();
		expect(register).not.toHaveBeenCalled();
	});
});

describe("an app account on this computer's backend", () => {
	const localSwitch = (
		targetCredentialId: string | null,
		accounts: AccountProfile[] = [account],
	) =>
		resolveAgentRuntimeCredentialPreparation({
			backendProfileId: "local",
			routeAuthority: routeAuthority(),
			action: { targetCredentialId },
			agent: agentFixture({ id: "agent-1", provider: "claude" }),
			accounts,
		});

	it("finds the account by its ID, and the provider's own login for none", () => {
		expect(localSwitch(account.id).targetCredentialId).toBe(account.id);
		expect(localSwitch(null).targetCredentialId).toBeNull();
	});

	it("finds the account of a login that goes by its folder's name (#3901)", () => {
		// The agent's own reference, as a pick that stays on it sends.
		expect(localSwitch("claude-account-b").targetCredentialId).toBe(account.id);
	});

	it("finds none for a near-miss name, another provider's folder or two folders of one name", () => {
		for (const id of ["claude-account", "claude-account-b2", "account-c"]) {
			expect(() => localSwitch(id)).toThrow("credential_reference_unavailable");
		}
		expect(() =>
			localSwitch("claude-account-b", [{ ...account, provider: "codex" }]),
		).toThrow("credential_reference_unavailable");
		expect(() =>
			localSwitch("claude-account-b", [
				account,
				{ ...account, id: "account-old", dir: "/backup/claude-account-b" },
			]),
		).toThrow("credential_reference_unavailable");
	});
});

describe("a login a remote backend registered", () => {
	const remoteAuthority = routeAuthority("ssh-profile-1");
	const registered = (referenceId: string, credentialGeneration: string) => ({
		schemaVersion: 1 as const,
		providerId: "claude",
		referenceId,
		credentialGeneration,
	});
	const remoteSwitch = (
		targetCredentialId: string | null,
		accounts: AccountProfile[] = [account],
	) =>
		resolveAgentRuntimeCredentialPreparation({
			backendProfileId: "ssh-profile-1",
			routeAuthority: remoteAuthority,
			action: { targetCredentialId },
			agent: agentFixture({ id: "agent-remote", provider: "claude" }),
			accounts,
		});

	it("runs on the registry's current generation, read on the exact route, copying nothing", async () => {
		registry.get.mockResolvedValueOnce({
			profiles: [
				registered("claude-work", "generation-work-3"),
				registered("claude-home", "generation-home-1"),
			],
		});
		const checkpoint = vi.fn();
		const prepare = remoteSwitch("claude-work");

		expect(prepare.targetCredentialId).toBe("claude-work");
		await expect(
			prepare(preparationLease(remoteAuthority, undefined, checkpoint)),
		).resolves.toEqual({
			kind: "credential_reference",
			reference_id: "claude-work",
			credential_generation: "generation-work-3",
		});
		expect(registry.client).toHaveBeenCalledWith("ssh-profile-1");
		expect(registry.get).toHaveBeenCalledExactlyOnceWith(
			"claude",
			remoteAuthority,
		);
		expect(checkpoint).toHaveBeenCalledTimes(2);
	});

	it("does not offer this computer's account on a remote backend", async () => {
		registry.get.mockResolvedValueOnce({
			profiles: [registered("claude-work", "generation-work-3")],
		});

		await expect(
			remoteSwitch(account.id)(preparationLease(remoteAuthority)),
		).rejects.toThrow("credential_reference_unavailable");
	});

	it("selects the provider's default login without reading the registry", async () => {
		await expect(
			remoteSwitch(null, [])(preparationLease(remoteAuthority)),
		).resolves.toEqual({ kind: "provider_default" });
		expect(registry.get).not.toHaveBeenCalled();
	});

	it("reads nothing on a route of another backend profile", async () => {
		await expect(
			remoteSwitch("claude-work")(
				preparationLease(routeAuthority("ssh-profile-2")),
			),
		).rejects.toMatchObject({ code: "client_backend_profile_mismatch" });
		expect(registry.get).not.toHaveBeenCalled();
	});

	it("stops when the route changes while the registry is read", async () => {
		let current = true;
		let answer!: (snapshot: unknown) => void;
		registry.get.mockReturnValueOnce(
			new Promise((resolve) => {
				answer = resolve;
			}),
		);
		const preparing = remoteSwitch("claude-work")(
			preparationLease(remoteAuthority, undefined, () => {
				if (!current) throw new Error("client_agent_runtime_transition_conflict");
			}),
		);
		await vi.waitFor(() => expect(registry.get).toHaveBeenCalledOnce());
		current = false;
		answer({ profiles: [registered("claude-work", "generation-work-3")] });

		await expect(preparing).rejects.toThrow(
			"client_agent_runtime_transition_conflict",
		);
	});
});
