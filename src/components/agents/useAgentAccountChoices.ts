import { useMemo } from "react";
import {
	inRecoveryGroup,
	recoveryGroupAllows,
} from "@/lib/agents/accountRecoveryContract";
import type { AgentRuntimeProjectionProjectV1 } from "@/lib/agents/agentRuntimeProfileSwitch";
import {
	agentLoginBackendProfileId,
	appAccountChoices,
	registryLoginChoices,
} from "@/lib/agents/agentAccountChoices";
import { loginAccount } from "@/lib/agents/agentLaunchCredential";
import {
	type BackendLoginRegistry,
	useBackendLogins,
} from "@/lib/agents/backendLoginRegistry";
import {
	type AccountChoice,
	type AccountChoices,
	loginDirectoryAmong,
	registeredLoginChoice,
} from "@/lib/agents/registeredLoginAccounts";
import type { AccountProfile, Agent, Provider } from "@/types";

/** The logins one Agent's account control offers besides its provider's
 * default, and how to find each. */
export interface AgentAccountChoices {
	readonly choices: readonly AccountChoice[];
	/** The offered login an ID names: a login a backend registered may carry
	 * several IDs. Undefined for none, or one not offered. */
	choiceOf(id: string | null | undefined): AccountChoice | undefined;
	/** The account an Agent on `id` reads as. A login the choices don't
	 * list, or not yet, is named as a registered login nobody named
	 * (`registeredLoginChoice`): never as the default. */
	current(id: string | null | undefined): AccountChoice | undefined;
	/** This computer's account with the ID, for the actions that need its
	 * folder (signing in, copying to a Host). Never one on a remote backend. */
	localAccount(id: string | null | undefined): AccountProfile | undefined;
	/** Whether the backend's recovery groups permit an automatic move/choice
	 * from `sourceId` (or default when absent) to `targetId`. */
	recoveryGroupAllows(
		sourceId: string | undefined,
		targetId: string,
	): boolean;
	/** Whether `accountId` (or default when absent) is named in any recovery
	 * group on this backend (which forbids automatic cross-provider moves). */
	inRecoveryGroup(accountId: string | undefined): boolean;
	/** Set when the logins are those a remote backend registered (#1432):
	 * that backend's profile, while they load, when they could not be read,
	 * and while it observes them. */
	readonly backend?: {
		readonly profileId: string;
		readonly loading: boolean;
		readonly failed: boolean;
		readonly observing: boolean;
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
		// A login the pool does not list, or not yet, is still a login: the
		// control names it as a registered login nobody named, and its menu
		// checks no row, so every pick is a real switch (#3901).
		const current = (id: string | null | undefined) =>
			choiceOf(id) ?? (id ? registeredLoginChoice(provider, id) : undefined);
		const activeRegistry = !backendProfileId
			? here
				? own.registry
				: undefined
			: remote.registry;
		const groups = activeRegistry?.policy?.groups;
		const profiles = activeRegistry?.profiles;
		const allowsGroup = (
			sourceId: string | undefined,
			targetId: string,
		) => recoveryGroupAllows(groups, profiles, sourceId, targetId);
		const isInGroup = (accountId: string | undefined) =>
			inRecoveryGroup(groups, profiles, accountId);
		if (!backendProfileId) {
			return {
				choices: pool.choices,
				choiceOf,
				current,
				localAccount: (id) =>
					id
						? loginAccount(provider, id, accounts, false)
						: undefined,
				recoveryGroupAllows: allowsGroup,
				inRecoveryGroup: isInGroup,
			};
		}
		return {
			choices: pool.choices,
			choiceOf,
			current,
			localAccount: () => undefined,
			recoveryGroupAllows: allowsGroup,
			inRecoveryGroup: isInGroup,
			backend: {
				profileId: backendProfileId,
				loading: remote.loading,
				failed: remote.failed,
				observing: remote.observing,
				loginDirectory: (id) =>
					id
						? loginDirectoryAmong(
								provider,
								id,
								remote.registry?.profiles ?? [],
							)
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
