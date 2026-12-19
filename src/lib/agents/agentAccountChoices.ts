import {
	type AgentRuntimeProjectionProjectV1,
	agentRuntimeTransitionBackendProfileId,
} from "@/lib/agents/agentRuntimeProfileSwitch";
import { PROVIDERS } from "@/lib/agents/providerCatalog";
import { supportsAccounts } from "@/lib/agents/providers";
import {
	type AccountChoice,
	type AccountChoices,
	accountChoices,
} from "@/lib/agents/registeredLoginAccounts";
import { t } from "@/lib/i18n";
import type { BackendLoginRegistry } from "@/lib/agents/backendLoginRegistry";
import type { AccountProfile, Agent, Provider } from "@/types";

// Which accounts an Agent's account control offers: this computer's, or the
// logins a remote backend registered on its host (#1432). The desktop
// selector and the phone's account sheet both take them from here, so they
// offer the same logins, and only those the Agent's switch can move to.

/**
 * The remote backend whose registered logins an agent's account moves take
 * (#1432): its profile, when the agent runs on an SSH Host's backend through
 * the runtime transition, which prepares a login there from that backend's
 * registry and copies nothing. Undefined for an agent on this computer, and
 * for one the app drives over a Host's Hmux, whose moves take this
 * computer's accounts.
 */
export function agentLoginBackendProfileId(
	agent: Agent,
	project: AgentRuntimeProjectionProjectV1 | undefined,
): string | undefined {
	return project?.kind === "ssh"
		? agentRuntimeTransitionBackendProfileId(agent, project)
		: undefined;
}

/** The most of a login's ID an unnamed row shows beside its name. */
const SHORT_ID_CHARACTERS = 12;

/** How a screen names a login: an unnamed one as such, with its ID (cut
 * short) beside it, never the ID alone. */
export function accountChoiceName(choice: AccountChoice): {
	name: string;
	id?: string;
} {
	if (!choice.unnamed) return { name: choice.name };
	return {
		name: t("agents.account.unnamedLogin"),
		id:
			choice.id.length > SHORT_ID_CHARACTERS
				? `${choice.id.slice(0, SHORT_ID_CHARACTERS - 1)}…`
				: choice.id,
	};
}

/** A login's name as one line of text, for a list that draws only text
 * (a select, the phone's sheet before it knew `unnamed`). */
export function accountChoiceLabel(choice: AccountChoice): string {
	const { name, id } = accountChoiceName(choice);
	return id ? `${name} · ${id}` : name;
}

/** The command that adds a login to a remote backend from any computer that
 * reaches it, where that backend signs the provider in on its host;
 * undefined for a provider it does not sign in. */
export function backendAddLoginCommand(
	provider: Provider,
	backendProfileId: string,
): string | undefined {
	return PROVIDERS[provider].backendSignIn
		? `dure accounts add ${provider} --backend ${backendProfileId}`
		: undefined;
}

/** This computer's accounts of the provider, each under its own ID. */
export function appAccountChoices(
	provider: Provider,
	accounts: readonly AccountProfile[],
): AccountChoices {
	const choices = supportsAccounts(provider)
		? accounts.filter((account) => account.provider === provider)
		: [];
	return { choices, choiceOf: (id) => id };
}

/** A backend's registered logins from its registry snapshot, with what it
 * observed of each when it was asked to. `accounts` are this computer's,
 * offered only on its own backend. */
export function registryLoginChoices(
	provider: Provider,
	snapshot: BackendLoginRegistry,
	accounts: readonly AccountProfile[] = [],
): AccountChoices {
	return accountChoices({
		provider,
		profiles: snapshot.profiles,
		policy: snapshot.policy,
		accounts,
		readings: snapshot.logins,
		names: snapshot.names,
	});
}
