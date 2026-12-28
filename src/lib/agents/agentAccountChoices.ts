import {
	agentCredentialReferenceId,
	loginAccount,
} from "@/lib/agents/agentLaunchCredential";
import {
	type AgentRuntimeProjectionProjectV1,
	agentRuntimeTransitionBackendProfileId,
} from "@/lib/agents/agentRuntimeProfileSwitch";
import { supportsAccounts } from "@/lib/agents/providers";
import {
	type AccountChoice,
	type AccountChoices,
	accountChoices,
	accountOfLoginId,
	registeredLoginChoice,
} from "@/lib/agents/registeredLoginAccounts";
import { t } from "@/lib/i18n";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import type { BackendLoginRegistry } from "@/lib/agents/backendLoginRegistry";
import type { RegisteredLoginReading } from "@/lib/usage/registeredLoginUsage";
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
	// Without a project in this window, a Terminal's binding says whether it
	// runs on this computer; it and a Chat both name their backend.
	const source = project?.kind ?? agent.runtimeBinding?.source;
	if (source === "local") return undefined;
	const profileId = agentRuntimeTransitionBackendProfileId(agent, project);
	return profileId === LOCAL_BACKEND_PROFILE ? undefined : profileId;
}

/** Whether an agent's logins are a remote backend's own
 * (`agentLoginBackendProfileId`). Its folders are not this computer's, so
 * this computer's accounts name one of them only by its very ID, never by a
 * folder of that name. An agent whose session names a Host's backend stays
 * one while no route to that backend is known. */
export function agentUsesBackendLogins(
	agent: Agent,
	project: AgentRuntimeProjectionProjectV1 | undefined,
): boolean {
	const binding = agent.runtimeBinding;
	return (
		agentLoginBackendProfileId(agent, project) !== undefined ||
		(binding?.runtime === "hmux_managed_v1" &&
			binding.source === "ssh" &&
			binding.backendProfileId !== undefined)
	);
}

/** This computer's account an agent's login is (`loginAccount`); undefined
 * for its provider's own login, and for one no account lists. */
export function agentLoginAccount(
	agent: Agent,
	project: AgentRuntimeProjectionProjectV1 | undefined,
	accounts: readonly AccountProfile[],
): AccountProfile | undefined {
	const referenceId = agentCredentialReferenceId(agent);
	return referenceId === undefined
		? undefined
		: loginAccount(
				agent.provider,
				referenceId,
				accounts,
				agentUsesBackendLogins(agent, project),
			);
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

/**
 * The label of the login `referenceId` names for `provider`, for a surface
 * that only names it (a Work list row, its hover card; #3901): the choice
 * the account control marks for it, from the same pool. On a remote backend
 * that is its `registry`, as last read; on this computer, this computer's
 * `accounts`. A login the pool does not list is named as a registered login
 * nobody named (`registeredLoginChoice`), never as the default and never by
 * its bare ID.
 */
export function loginLabel(
	provider: Provider,
	referenceId: string,
	accounts: readonly AccountProfile[],
	registry?: BackendLoginRegistry,
): string {
	const pool = registry
		? registryLoginChoices(provider, registry)
		: appAccountChoices(provider, accounts);
	const choice = pool.choices.find(
		(each) => each.id === pool.choiceOf(referenceId),
	);
	return accountChoiceName(
		choice ?? registeredLoginChoice(provider, referenceId),
	).name;
}

/** This computer's accounts of the provider, each under its own ID, with
 * what this computer's backend observed of its login when its `registry` is
 * given (`appAccountReadings`). An ID that names an account's folder, as a
 * login registered from the CLI goes by, is that account's choice
 * (`accountOfLoginId`): an agent on it is on that account, not on the
 * default. */
export function appAccountChoices(
	provider: Provider,
	accounts: readonly AccountProfile[],
	registry?: BackendLoginRegistry,
): AccountChoices {
	const own = supportsAccounts(provider)
		? accounts.filter((account) => account.provider === provider)
		: [];
	const readings = registry && appAccountReadings(provider, registry, own);
	const blocked = registry && appAccountBlocked(provider, registry, own);
	const choices: AccountChoice[] = own.map((account) => {
		const reading = readings?.get(account.id);
		const conflict = blocked?.get(account.id);
		// The account itself when nothing is added: views compare the current
		// account by identity.
		if (!reading && !conflict) return account;
		return {
			...account,
			...(reading ? { reading } : {}),
			...(conflict ? { blocked: conflict } : {}),
		};
	});
	return { choices, choiceOf: (id) => accountOfLoginId(own, id)?.id ?? id };
}

function appAccountBlocked(
	provider: Provider,
	registry: BackendLoginRegistry,
	accounts: readonly AccountProfile[],
): ReadonlyMap<string, AccountChoice["blocked"]> {
	const blocked = new Map<string, AccountChoice["blocked"]>();
	if (!registry.blockedProfiles?.length) return blocked;
	const own = accounts.filter((account) => account.provider === provider);
	const { choices, choiceOf } = registryLoginChoices(provider, registry, own);
	for (const { id } of own) {
		const conflict = choices.find((choice) => choice.id === choiceOf(id))?.blocked;
		if (conflict) blocked.set(id, conflict);
	}
	return blocked;
}

/** What this computer's backend observed of each of this computer's
 * accounts of the provider, by account ID: the reading of the login its
 * `registry` merges the account into. An account the backend has not
 * registered, or a registry read without observing, gives none. */
export function appAccountReadings(
	provider: Provider,
	registry: BackendLoginRegistry,
	accounts: readonly AccountProfile[],
): ReadonlyMap<string, RegisteredLoginReading> {
	const readings = new Map<string, RegisteredLoginReading>();
	if (!registry.logins) return readings;
	const own = accounts.filter((account) => account.provider === provider);
	const { choices, choiceOf } = registryLoginChoices(provider, registry, own);
	for (const { id } of own) {
		const reading = choices.find((choice) => choice.id === choiceOf(id))?.reading;
		if (reading) readings.set(id, reading);
	}
	return readings;
}

/** A registry whose readings keep only sign-in status, signed-out detail, and
 * sign-in end date, leaving usage numbers to this computer's own usage report
 * (#2658). */
export function signedInOnlyRegistry(
	registry: BackendLoginRegistry | undefined,
): BackendLoginRegistry | undefined {
	if (!registry?.logins) return registry;
	return {
		...registry,
		logins: new Map(
			[...registry.logins].map(
				([generation, { signedIn, signedOut, loginExpiresAtMs }]) => [
					generation,
					{
						signedIn,
						...(signedOut ? { signedOut } : {}),
						...(loginExpiresAtMs != null ? { loginExpiresAtMs } : {}),
						usage: null,
					},
				],
			),
		),
	};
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
		blockedProfiles: snapshot.blockedProfiles,
	});
}
