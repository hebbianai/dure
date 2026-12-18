// What a switch that keeps a conversation does to the accounts of a provider
// that finds a conversation by its account (#2046): an account from before
// accounts shared conversations starts to, once the person agreed. The
// backend owns the change and says which accounts still need it.
import { sharingUnsupported } from "@/lib/agents/accountSwitchFailure";
import { freshCredentialSwitchEligibility } from "@/lib/agents/freshCredentialSwitch";
import { agentLoginBackendProfileId } from "@/lib/agents/agentAccountChoices";
import { agentCredentialReferenceId } from "@/lib/agents/agentLaunchCredential";
import { agentRuntimeTransitionBackendProfileId } from "@/lib/agents/agentRuntimeProfileSwitch";
import { PROVIDERS } from "@/lib/agents/providerCatalog";
import { accountChoices } from "@/lib/agents/registeredLoginAccounts";
import {
	createAccountRecoveryClient,
	type OwnConversations,
} from "@/lib/ipc/dureAccountRecovery";
import { hmuxPaneConversationId } from "@/lib/terminal/terminalBinding";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** An account a switch changes, and what it keeps to itself. */
export interface AccountToShare {
	readonly accountId: string;
	/** The folder that holds its old conversation folders as they were. */
	readonly keptFolder: string;
	/** Files that will be in that folder only. Never a conversation. */
	readonly staysBehind: number;
}

/** The accounts among `own` that a switch from `source` to `target` changes;
 * the provider's own login (null) never does. A login can be registered under
 * several IDs, which `choiceOf` maps to one, and is listed once, by the ID the
 * caller knows it by. One login on both sides is no move, so nothing changes. */
export function accountsToShare(
	own: readonly OwnConversations[],
	source: string | null,
	target: string | null,
	choiceOf: (id: string) => string = (id) => id,
): AccountToShare[] {
	if (source && target && choiceOf(source) === choiceOf(target)) return [];
	return [source, target].flatMap((accountId) => {
		const found =
			accountId !== null &&
			own.find(
				({ profile }) => choiceOf(profile.referenceId) === choiceOf(accountId),
			);
		return found
			? [
					{
						accountId,
						keptFolder: found.keptFolder,
						staysBehind: found.staysBehind,
					},
				]
			: [];
	});
}

/** Reads which accounts a switch of `agent` to `target` would change. None for
 * a provider that finds its conversations anywhere, and for an agent with no
 * conversation to keep, as far as this app knows: the backend may know of one
 * and have refused the switch for it (`refused`). */
export async function readAccountsToShare(
	agent: Agent,
	target: string | null,
	{
		refused = false,
		client = createAccountRecoveryClient,
	}: {
		refused?: boolean;
		client?: typeof createAccountRecoveryClient;
	} = {},
): Promise<AccountToShare[]> {
	const { provider } = agent;
	if (!PROVIDERS[provider].accountsThroughDure) return [];
	const state = useStore.getState();
	const binding = agent.runtimeBinding;
	const runtime =
		binding?.runtime === "hmux_managed_v1"
			? state.sessionAgentRuntimeState[binding.sessionId]
			: undefined;
	if (
		!refused &&
		(!(hmuxPaneConversationId(binding) ?? agent.conversationId) ||
			freshCredentialSwitchEligibility(agent, runtime).eligible)
	) {
		return [];
	}
	const project = state.projects.find(({ id }) => id === agent.projectId);
	const profileId = agentRuntimeTransitionBackendProfileId(agent, project);
	if (!profileId) return [];
	const { ownConversations, profiles, policy } =
		await client(profileId).get(provider);
	if (!ownConversations) throw sharingUnsupported();
	const { choiceOf } = accountChoices({
		provider,
		profiles,
		policy,
		// This computer's accounts name folders of its own backend only.
		accounts: agentLoginBackendProfileId(agent, project) ? [] : state.accounts,
	});
	return accountsToShare(
		ownConversations,
		agentCredentialReferenceId(agent) ?? null,
		target,
		choiceOf,
	);
}
