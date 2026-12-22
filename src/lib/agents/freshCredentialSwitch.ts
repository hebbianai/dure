import { supportsBackendRuntime } from "@/lib/agents/providers";
import { t } from "@/lib/i18n";
import type { HmuxAgentRuntimeState } from "@/lib/ipc";
import { credentialMigrationIdentityBlock } from "@/lib/sessions/managed/conversationIdentityReadiness";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import { type Agent, PROVIDERS } from "@/types";

export type FreshCredentialSwitchEligibility =
	| { eligible: true }
	| {
			eligible: false;
			reason:
				| "not_local_managed"
				| "conversation_already_started"
				| "fresh_state_unverified"
				| "credential_switch_pending";
	  };

/** A local managed Agent may take the destructive fresh path only when the
 * Host proves that it is idle and has never completed a turn. A missing
 * client conversation projection is not proof that the conversation is new. */
export function freshCredentialSwitchEligibility(
	agent: Agent | undefined,
	runtime?: HmuxAgentRuntimeState,
): FreshCredentialSwitchEligibility {
	if (
		agent?.runtimeBinding?.runtime !== "hmux_managed_v1" ||
		agent.runtimeBinding.source !== "local"
	) {
		return { eligible: false, reason: "not_local_managed" };
	}
	if (managedConversationId(agent)) {
		return { eligible: false, reason: "conversation_already_started" };
	}
	if (
		runtime?.lifecycle !== "running" ||
		runtime.activity !== "waiting" ||
		runtime.turnCompletedCount !== "0"
	) {
		return {
			eligible: false,
			reason:
				runtime?.turnCompletedCount && runtime.turnCompletedCount !== "0"
					? "conversation_already_started"
					: "fresh_state_unverified",
		};
	}
	if (agent.pendingCredentialSwitch) {
		return { eligible: false, reason: "credential_switch_pending" };
	}
	return { eligible: true };
}

/** The backend can own a Chat without any terminal binding. Only an SSH
 * terminal with no backend still needs a host-side switch for these providers. */
export function usesBackendCredentialSwitch(agent: Agent): boolean {
	const binding = agent.runtimeBinding;
	const directSsh =
		agent.interactionProfile === undefined &&
		binding?.runtime === "hmux_managed_v1" &&
		binding.source === "ssh" &&
		binding.backendProfileId === undefined;
	return supportsBackendRuntime(agent.provider) && !directSsh;
}

/** What stops a switch the app carries out itself, without a backend.
 * Established-session migration remains identity-gated. A source without a
 * conversation may take the journaled fresh replacement path. A provider
 * that finds a conversation by its account (`accountsThroughDure`) takes only
 * that fresh path: just a backend can let its accounts share one (#2046). */
export function managedCredentialSwitchIdentityBlock(
	agent: Agent,
	runtime?: HmuxAgentRuntimeState,
) {
	const provider = PROVIDERS[agent.provider];
	if (
		provider?.accountsThroughDure &&
		!freshCredentialSwitchEligibility(agent, runtime).eligible
	) {
		const code = "account_switch_conversation_stays";
		return {
			code,
			message: code,
			reason: t("agents.account.conversationStaysOnAccount", {
				label: provider.label,
			}),
		};
	}
	const identityBlock = credentialMigrationIdentityBlock(
		managedConversationId(agent),
		agent.conversationIdentity,
	);
	if (!identityBlock) return undefined;
	return freshCredentialSwitchEligibility(agent, runtime).eligible
		? undefined
		: identityBlock;
}

/** Keeps a credential failure tied to the identity fact that actually blocked it. */
export function managedCredentialSwitchFailureMessage(
	agent: Agent | undefined,
	error: unknown,
): string {
	// The error's own words: never its class name in front of them (#2662).
	const failure = error instanceof Error ? error.message : String(error);
	if (!agent) return failure;
	const identityBlock = managedCredentialSwitchIdentityBlock(agent);
	const reason = identityBlock?.reason;
	if (!identityBlock || !reason) return failure;
	// Without the runtime no agent counts as fresh here, so the account rule
	// only explains a failure that names it.
	if (
		identityBlock.code === "account_switch_conversation_stays" &&
		!failure.includes(identityBlock.code)
	) {
		return failure;
	}
	return failure.includes(identityBlock.code)
		? reason
		: `${failure}\n\n${reason}`;
}
