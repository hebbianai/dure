import {
	sameAgentExecutionProfileV1,
	type AgentInteractionBindingV1,
	type AgentExecutionProfileV1,
} from "@/lib/agents/chat/agentConversationContract";
import type { SharedAgentConversationTarget } from "@/lib/agents/chat/sharedAgentConversation";
import { providerAccountDirectoryName } from "@/lib/agents/providers";
import { registryLoginChoices } from "@/lib/agents/agentAccountChoices";
import type { BackendLoginRegistry } from "@/lib/agents/backendLoginRegistry";
import {
	type AccountChoices,
	registeredLoginProfile,
} from "@/lib/agents/registeredLoginAccounts";
import { createAccountRecoveryClient } from "@/lib/ipc/dureAccountRecovery";
import { createDureAgentRuntimeClient } from "@/lib/ipc/dureAgentRuntime";
import { sameDureBackendRouteAuthority } from "@/lib/ipc/dureBackendRoute";
import { registerDureProviderCredentialProfile } from "@/lib/ipc/dureProviderCredentialProfile";
import { t } from "@/lib/i18n";
import type { AccountProfile, Provider } from "@/types";

/** The logins a shared conversation offers, from its server's registry
 * (`useBackendLogins`): a remote server's own, each with what it observed of
 * it, and on this computer's server its personal accounts too, which an
 * explicit selection registers there. */
export function sharedConversationChoices(
	target: SharedAgentConversationTarget,
	provider: Provider,
	registry: BackendLoginRegistry,
	localAccounts: readonly AccountProfile[],
): AccountChoices {
	return registryLoginChoices(
		provider,
		registry,
		target.authority.target.source === "local" ? localAccounts : [],
	);
}

/** A shared conversation has no IDE Agent or pane identity. Use the same runtime
 * service as panes, fenced by the conversation and server the user is viewing. */
export async function switchSharedConversationAccount(
	target: SharedAgentConversationTarget,
	binding: AgentInteractionBindingV1,
	accountId: string | null,
	localAccounts: readonly AccountProfile[],
) {
	const client = createDureAgentRuntimeClient({
		profileId: target.authority.profileId,
	});
	const source = await client.inspectExact(target.agentId, target.authority);
	if (
		source.state !== "stable" ||
		source.interactionProfile !== "structured_protocol" ||
		source.agentId !== binding.agentId ||
		source.providerId !== binding.providerId ||
		source.interactionSessionId !== binding.interactionSessionId ||
		source.providerConversationRef !== binding.providerConversationRef ||
		!sameAgentExecutionProfileV1(
			source.executionProfile,
			binding.executionProfile,
		) ||
		!sameDureBackendRouteAuthority(source.routeAuthority, target.authority) ||
		(source.binding &&
			(source.binding.runtime.runtimeGeneration !==
				binding.runtime.runtimeGeneration ||
				source.binding.runtime.providerEpoch !== binding.runtime.providerEpoch))
	)
		throw new Error(t("agents.runtime.switchFailed"));

	let executionProfile: AgentExecutionProfileV1 = { kind: "provider_default" };
	if (accountId !== null) {
		const local =
			target.authority.target.source === "local"
				? localAccounts.find(
						(account) =>
							account.id === accountId &&
							account.provider === source.providerId,
					)
				: undefined;
		if (local) {
			executionProfile = await registerDureProviderCredentialProfile(
				{
					providerId: source.providerId,
					referenceId: local.id,
					profileDirectoryName: providerAccountDirectoryName(local),
				},
				{
					profileId: target.authority.profileId,
					routeAuthority: target.authority,
				},
			);
		} else {
			const snapshot = await createAccountRecoveryClient(
				target.authority.profileId,
			).get(source.providerId, target.authority);
			const registered = registeredLoginProfile(snapshot.profiles, accountId);
			if (!registered) throw new Error(t("agents.runtime.switchFailed"));
			executionProfile = registered;
		}
	}
	const result = await client.transition({
		agentId: target.agentId,
		expectedSourceRevision: source.selectionRevision,
		targetInteractionProfile: "structured_protocol",
		targetExecutionProfile: executionProfile,
		sourceStopPolicy: "preserve",
		routeAuthority: target.authority,
	});
	if (
		result.interactionProfile !== "structured_protocol" ||
		result.providerId !== source.providerId ||
		!sameAgentExecutionProfileV1(result.executionProfile, executionProfile) ||
		result.providerConversationRef !== source.providerConversationRef ||
		!sameDureBackendRouteAuthority(result.routeAuthority, target.authority)
	) {
		throw new Error(t("agents.runtime.switchFailed"));
	}
	return result;
}
