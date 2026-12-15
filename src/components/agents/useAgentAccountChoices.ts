import { useMemo } from "react";
import type { AgentRuntimeProjectionProjectV1 } from "@/lib/agents/agentRuntimeProfileSwitch";
import {
	agentLoginBackendProfileId,
	appAccountChoices,
	useRemoteLoginChoices,
} from "@/lib/agents/agentAccountChoices";
import type {
	AccountChoice,
	AccountChoices,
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
	 * doesn't list, or not yet, reads as its ID: never as the default. */
	current(id: string | null | undefined): AccountChoice | undefined;
	/** This computer's account with the ID, for the actions that need its
	 * folder (signing in, copying to a Host). Never one on a remote backend. */
	localAccount(id: string | null | undefined): AccountProfile | undefined;
	/** Set when the logins are those a remote backend registered (#1432):
	 * that backend's profile, while they load, and when they could not be
	 * read. */
	readonly backend?: {
		readonly profileId: string;
		readonly loading: boolean;
		readonly failed: boolean;
		retry(): void;
	};
}

const NONE: AccountChoices = { choices: [], choiceOf: (id) => id };

/**
 * The account control's choices for `agent` in its `project` (see
 * `agentAccountChoices`): on a remote backend, the logins it registered on
 * its host, observed each time `open` turns on; everywhere else, this
 * computer's `accounts`. Every surface that switches an Agent's account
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
	const remote = useRemoteLoginChoices(backendProfileId, agent.provider, open);
	return useMemo(() => {
		const pool = backendProfileId
			? (remote.choices ?? NONE)
			: appAccountChoices(agent.provider, accounts);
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
			current: (id) => choiceOf(id) ?? (id ? { id, name: id } : undefined),
			localAccount: () => undefined,
			backend: {
				profileId: backendProfileId,
				loading: remote.loading,
				failed: remote.failed,
				retry: remote.retry,
			},
		};
	}, [
		accounts,
		agent.provider,
		backendProfileId,
		remote.choices,
		remote.loading,
		remote.failed,
		remote.retry,
	]);
}
