import { useMemo } from "react";
import type { AgentRuntimeProjectionProjectV1 } from "@/lib/agents/agentRuntimeProfileSwitch";
import {
	agentLoginBackendProfileId,
	appAccountChoices,
	backendAddLoginCommand,
	registryLoginChoices,
} from "@/lib/agents/agentAccountChoices";
import { useBackendLogins } from "@/lib/agents/backendLoginRegistry";
import {
	type AccountChoice,
	type AccountChoices,
	registeredLoginChoice,
} from "@/lib/agents/registeredLoginAccounts";
import type { AccountProfile, Agent } from "@/types";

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
		retry(): void;
	};
}

const NONE: AccountChoices = { choices: [], choiceOf: (id) => id };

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
	}: {
		accounts: readonly AccountProfile[];
		project: AgentRuntimeProjectionProjectV1 | undefined;
	},
	open: boolean,
): AgentAccountChoices {
	const backendProfileId = agentLoginBackendProfileId(agent, project);
	const remote = useBackendLogins(backendProfileId, agent.provider, {
		open,
		observe: true,
	});
	// An Agent on this computer: its backend says which of this computer's
	// logins the provider refused (#2658); their numbers stay this computer's.
	const own = useBackendLogins(
		backendProfileId ? undefined : "local",
		agent.provider,
		{ open, observe: true },
	);
	return useMemo(() => {
		const pool = !backendProfileId
			? appAccountChoices(agent.provider, accounts, own.registry)
			: remote.registry
				? registryLoginChoices(agent.provider, remote.registry)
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
							account.id === id && account.provider === agent.provider,
					),
			};
		}
		return {
			choices: pool.choices,
			choiceOf,
			current: (id) =>
				choiceOf(id) ??
				(id ? registeredLoginChoice(agent.provider, id) : undefined),
			localAccount: () => undefined,
			backend: {
				profileId: backendProfileId,
				loading: remote.loading,
				failed: remote.failed,
				observing: remote.observing,
				addLoginCommand: backendAddLoginCommand(
					agent.provider,
					backendProfileId,
				),
				retry: remote.retry,
			},
		};
	}, [
		accounts,
		agent.provider,
		backendProfileId,
		own.registry,
		remote.registry,
		remote.loading,
		remote.failed,
		remote.observing,
		remote.retry,
	]);
}
