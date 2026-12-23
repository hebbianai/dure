import { useMemo } from "react";
import type { AgentRuntimeProjectionProjectV1 } from "@/lib/agents/agentRuntimeProfileSwitch";
import {
	agentLoginBackendProfileId,
	appAccountChoices,
	backendAddLoginCommand,
	registryLoginChoices,
} from "@/lib/agents/agentAccountChoices";
import {
	type BackendLoginRegistry,
	useBackendLogins,
} from "@/lib/agents/backendLoginRegistry";
import {
	type AccountChoice,
	type AccountChoices,
	loginReferenceIds,
	registeredLoginChoice,
	registeredLoginDirectory,
} from "@/lib/agents/registeredLoginAccounts";
import type { AccountProfile, Agent, Provider } from "@/types";

/** The logins one Agent's account control offers besides its provider's
 * default, and how to find each. */
export interface AgentAccountChoices {
	readonly choices: readonly AccountChoice[];
	/** The offered login an ID names: a login a backend registered may carry
	 * several IDs. Undefined for none, or one not offered. */
	choiceOf(id: string | null | undefined): AccountChoice | undefined;
	/** The account an Agent on `id` reads as. On a remote backend a login it
	 * doesn't list, or not yet, is named by its ID as the backend's own
	 * choices would be: never as the default. */
	current(id: string | null | undefined): AccountChoice | undefined;
	/** This computer's account with the ID, for the actions that need its
	 * folder (signing in, copying to a Host). Never one on a remote backend. */
	localAccount(id: string | null | undefined): AccountProfile | undefined;
	/** Set when the logins are those a remote backend registered (#1432):
	 * that backend's profile, while they load, when they could not be read,
	 * while it observes them, and the command that adds one there. */
	readonly backend?: {
		readonly profileId: string;
		readonly loading: boolean;
		readonly failed: boolean;
		readonly observing: boolean;
		readonly addLoginCommand?: string;
		/** The folder of the login an ID names on that backend's host, when one
		 * of the login's IDs names it. */
		loginDirectory(id: string | null | undefined): string | undefined;
		retry(): void;
	};
}

const NONE: AccountChoices = { choices: [], choiceOf: (id) => id };

/** A registry whose readings say only whether each login is signed in. */
function signedInOnly(
	registry: BackendLoginRegistry | undefined,
): BackendLoginRegistry | undefined {
	if (!registry?.logins) return registry;
	return {
		...registry,
		logins: new Map(
			[...registry.logins].map(([generation, { signedIn }]) => [
				generation,
				{ signedIn, usage: null },
			]),
		),
	};
}

/**
 * The account control's choices for `agent` in its `project` (see
 * `agentAccountChoices`): on a remote backend, the logins it registered on
 * its host, observed each time `open` turns on; everywhere else, this
 * computer's `accounts`, with what this computer's backend observed of
 * their logins, also each time `open` turns on. Every surface that switches an Agent's account
 * (pane toolbars, the Work view, the large window) offers these.
 */
export function useAgentAccountChoices(
	agent: Agent,
	{
		accounts,
		project,
		provider = agent.provider,
	}: {
		accounts: readonly AccountProfile[];
		project: AgentRuntimeProjectionProjectV1 | undefined;
		/** Another provider's logins where the Agent runs, which it can go
		 * on with as the same agent (#2857); its own by default. */
		provider?: Provider;
	},
	open: boolean,
): AgentAccountChoices {
	const backendProfileId = agentLoginBackendProfileId(agent, project);
	const remote = useBackendLogins(backendProfileId, provider, {
		open,
		observe: true,
	});
	// An Agent on this computer: its backend says which of this computer's
	// logins the provider refused (#2658). Only that: their numbers stay this
	// computer's collector's. An Agent on an SSH Host reads nothing here, since
	// the Host's copy of a login may differ.
	const here = !backendProfileId && project?.kind !== "ssh";
	const own = useBackendLogins(here ? "local" : undefined, provider, {
		open,
		observe: true,
	});
	return useMemo(() => {
		const pool = !backendProfileId
			? appAccountChoices(
					provider,
					accounts,
					here ? signedInOnly(own.registry) : undefined,
				)
			: remote.registry
				? registryLoginChoices(provider, remote.registry)
				: NONE;
		const choiceOf = (id: string | null | undefined) =>
			id
				? pool.choices.find((choice) => choice.id === pool.choiceOf(id))
				: undefined;
		if (!backendProfileId) {
			return {
				choices: pool.choices,
				choiceOf,
				current: choiceOf,
				localAccount: (id) =>
					accounts.find(
						(account) =>
							account.id === id && account.provider === provider,
					),
			};
		}
		return {
			choices: pool.choices,
			choiceOf,
			current: (id) =>
				choiceOf(id) ??
				(id ? registeredLoginChoice(provider, id) : undefined),
			localAccount: () => undefined,
			backend: {
				profileId: backendProfileId,
				loading: remote.loading,
				failed: remote.failed,
				observing: remote.observing,
				addLoginCommand: backendAddLoginCommand(
					provider,
					backendProfileId,
				),
				loginDirectory: (id) =>
					id
						? loginReferenceIds(
								{ id, provider },
								remote.registry && [
									{
										providerId: provider,
										profiles: remote.registry.profiles,
									},
								],
							)
								.map((ref) => registeredLoginDirectory(provider, ref))
								.find((directory) => directory !== undefined)
						: undefined,
				retry: remote.retry,
			},
		};
	}, [
		accounts,
		provider,
		backendProfileId,
		here,
		own.registry,
		remote.registry,
		remote.loading,
		remote.failed,
		remote.observing,
		remote.retry,
	]);
}
