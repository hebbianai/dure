import type { AgentExecutionProfileV1 } from "@/lib/agents/chat/agentConversationContract";
import { providerAccountDirectoryName } from "@/lib/agents/providers";
import {
	accountOfLoginId,
	registeredLoginProfile,
} from "@/lib/agents/registeredLoginAccounts";
import { createAccountRecoveryClient } from "@/lib/ipc/dureAccountRecovery";
import type { DureAgentRuntimeProjectionContextV1 } from "@/lib/ipc/dureAgentRuntime";
import { DureBackendRequestError } from "@/lib/ipc/dureBackend";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { registerDureProviderCredentialProfile } from "@/lib/ipc/dureProviderCredentialProfile";
import type { AccountProfile, Agent, Provider } from "@/types";

export interface AgentRuntimeCredentialPreparationInput {
	provider: Provider;
	backendProfileId: string;
	account?: AccountProfile;
}

interface AgentRuntimePreparationLease {
	readonly routeAuthority: DureBackendRouteAuthorityV1;
	checkpoint(): void;
	assertRouteAuthority(): Promise<void>;
}

/** Runs only after an explicit action resolves its exact backend authority.
 * The supplied checkpoint fences that route before every externally visible
 * preparation stage. */
export type AgentRuntimeCredentialPreparation = ((
	lease: AgentRuntimePreparationLease,
) => Promise<AgentExecutionProfileV1>) & {
	readonly targetCredentialId: string | null;
};

export interface AgentRuntimeCredentialAction {
	readonly targetCredentialId: string | null;
}

export interface AgentRuntimeCredentialActionContext {
	/** A new agent's provider, before it has a projection or an Agent. */
	readonly provider?: Provider;
	readonly backendProfileId: string;
	readonly routeAuthority: DureBackendRouteAuthorityV1;
	readonly action: AgentRuntimeCredentialAction;
	readonly projectionContext?: DureAgentRuntimeProjectionContextV1;
	readonly agent: Agent | undefined;
	readonly accounts: readonly AccountProfile[];
}

interface AgentRuntimeCredentialSwitchDependencies {
	register: typeof registerDureProviderCredentialProfile;
}

const defaultDependencies: AgentRuntimeCredentialSwitchDependencies = {
	register: registerDureProviderCredentialProfile,
};

function routeFailure(code: string, message: string): never {
	throw new DureBackendRequestError(code, message, {
		kind: "authority_changed",
	});
}

function assertLeaseProfile(
	lease: AgentRuntimePreparationLease,
	backendProfileId: string,
) {
	lease.checkpoint();
	if (lease.routeAuthority.profileId !== backendProfileId) {
		routeFailure(
			"client_backend_profile_mismatch",
			"backend route and runtime profile disagree",
		);
	}
}

/** Builds one lease-fenced preparation of an app account on this computer's
 * backend, shared by profile and credential switches and new agents: the
 * backend registers the account's profile directory and answers the exact
 * generation it fenced. */
export function createAgentRuntimeCredentialPreparation(
	input: AgentRuntimeCredentialPreparationInput,
	dependencies: AgentRuntimeCredentialSwitchDependencies = defaultDependencies,
): AgentRuntimeCredentialPreparation {
	const prepare = async (lease: AgentRuntimePreparationLease) => {
		assertLeaseProfile(lease, input.backendProfileId);
		let executionProfile: AgentExecutionProfileV1 = {
			kind: "provider_default",
		};
		if (input.account) {
			// Registration admits this exact route at the native request boundary;
			// a separate route query duplicates that check before the actual write.
			executionProfile = await dependencies.register(
				{
					providerId: input.provider,
					referenceId: input.account.id,
					profileDirectoryName: providerAccountDirectoryName(input.account),
				},
				{
					profileId: input.backendProfileId,
					routeAuthority: lease.routeAuthority,
				},
			);
		}
		lease.checkpoint();
		return executionProfile;
	};
	return Object.assign(prepare, {
		targetCredentialId: input.account?.id ?? null,
	});
}

/** Prepares a login a remote backend registered on its own host (#1432):
 * the backend's registry, read on the exact route, names its current
 * credential generation. Nothing is copied to the host and nothing is
 * registered; an ID that backend no longer lists is unavailable. */
function createRegisteredLoginPreparation({
	provider,
	backendProfileId,
	targetCredentialId,
}: {
	provider: Provider;
	backendProfileId: string;
	targetCredentialId: string | null;
}): AgentRuntimeCredentialPreparation {
	const prepare = async (
		lease: AgentRuntimePreparationLease,
	): Promise<AgentExecutionProfileV1> => {
		assertLeaseProfile(lease, backendProfileId);
		if (targetCredentialId === null) return { kind: "provider_default" };
		const { profiles } = await createAccountRecoveryClient(
			backendProfileId,
		).get(provider, lease.routeAuthority);
		lease.checkpoint();
		const executionProfile = registeredLoginProfile(
			profiles,
			targetCredentialId,
		);
		if (!executionProfile) throw new Error("credential_reference_unavailable");
		return executionProfile;
	};
	return Object.assign(prepare, { targetCredentialId });
}

/** Resolve credential material only after the action has observed its exact
 * runtime route: a switch's, or a new agent's launch. The UI contributes the
 * selected credential id; provider comes from the launch or the typed
 * projection, and the route says whose login it is: an app account on this
 * computer's backend, or a login a remote backend registered on its host. */
export function resolveAgentRuntimeCredentialPreparation({
	provider: launchProvider,
	backendProfileId,
	routeAuthority,
	action,
	projectionContext,
	agent,
	accounts,
}: AgentRuntimeCredentialActionContext): AgentRuntimeCredentialPreparation {
	const provider =
		launchProvider ?? projectionContext?.agent.providerId ?? agent?.provider;
	if (!provider) {
		throw new Error("client_agent_runtime_transition_conflict");
	}
	if (routeAuthority.target.source === "ssh") {
		return createRegisteredLoginPreparation({
			provider,
			backendProfileId,
			targetCredentialId: action.targetCredentialId,
		});
	}
	// A login registered from the CLI goes by its folder's name: the app
	// account that uses that folder is the same login (`accountOfLoginId`),
	// so staying on it, or resuming on it, finds it (#3901).
	const account =
		action.targetCredentialId === null
			? undefined
			: accountOfLoginId(
					accounts.filter((candidate) => candidate.provider === provider),
					action.targetCredentialId,
				);
	if (action.targetCredentialId !== null && !account) {
		throw new Error("credential_reference_unavailable");
	}
	return createAgentRuntimeCredentialPreparation({
		provider,
		backendProfileId,
		account,
	});
}
