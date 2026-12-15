import { useCallback, useEffect, useRef, useState } from "react";
import {
	type AgentRuntimeProjectionProjectV1,
	agentRuntimeTransitionBackendProfileId,
} from "@/lib/agents/agentRuntimeProfileSwitch";
import { supportsAccounts } from "@/lib/agents/providers";
import {
	type AccountChoices,
	accountChoices,
} from "@/lib/agents/registeredLoginAccounts";
import {
	createAccountRecoveryClient,
	type RecoverySettingsSnapshot,
} from "@/lib/ipc/dureAccountRecovery";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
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
	snapshot: Pick<RecoverySettingsSnapshot, "profiles" | "policy" | "logins">,
	accounts: readonly AccountProfile[] = [],
): AccountChoices {
	return accountChoices({
		provider,
		profiles: snapshot.profiles,
		policy: snapshot.policy,
		accounts,
		readings: snapshot.logins,
	});
}

/**
 * A backend's login choices for the provider (`registryLoginChoices`). With
 * `observeLogins` each choice carries what the backend observed of the login
 * on its host; a menu asks only while open, since that asks the provider
 * about every login.
 */
export async function readLoginChoices({
	profileId,
	provider,
	routeAuthority,
	accounts = [],
	observeLogins = false,
}: {
	profileId: string;
	provider: Provider;
	routeAuthority?: DureBackendRouteAuthorityV1;
	accounts?: readonly AccountProfile[];
	observeLogins?: boolean;
}): Promise<AccountChoices> {
	const snapshot = await createAccountRecoveryClient(profileId).get(
		provider,
		routeAuthority,
		{ observeLogins },
	);
	return registryLoginChoices(provider, snapshot, accounts);
}

interface RemoteLoginChoices {
	/** The latest choices read; undefined until the first read answers. */
	readonly choices?: AccountChoices;
	/** No choices are known yet: the first read is still out, or failed. */
	readonly loading: boolean;
	readonly failed: boolean;
	retry(): void;
}

/** A remote backend's login choices for one provider, read once it is
 * known and again, observed, each time `observe` turns on. Once choices are
 * known they stay offered while a later read runs, and when it fails.
 * Nothing is read without a profile. */
export function useRemoteLoginChoices(
	profileId: string | undefined,
	provider: Provider,
	observe: boolean,
): RemoteLoginChoices {
	const key = profileId && `${profileId}\u0000${provider}`;
	const [state, setState] = useState<{
		key?: string;
		choices?: AccountChoices;
		loading: boolean;
		failed: boolean;
	}>({ loading: false, failed: false });
	const [revision, setRevision] = useState(0);
	// The key whose choices were read: reading again is then up to `observe`.
	const read = useRef<string>(undefined);
	useEffect(() => {
		if (!profileId || !key || (read.current === key && !observe)) return;
		let current = true;
		setState((previous) => ({
			...(previous.key === key ? previous : {}),
			key,
			loading: true,
			failed: false,
		}));
		void readLoginChoices({ profileId, provider, observeLogins: observe }).then(
			(choices) => {
				if (!current) return;
				read.current = key;
				setState({ key, choices, loading: false, failed: false });
			},
			() => {
				if (current)
					setState((previous) => ({ ...previous, loading: false, failed: true }));
			},
		);
		return () => {
			current = false;
		};
	}, [profileId, provider, key, observe, revision]);
	const retry = useCallback(() => setRevision((value) => value + 1), []);
	const own = state.key === key ? state : undefined;
	const known = own?.choices !== undefined;
	return {
		choices: own?.choices,
		loading: !!key && !known && (own?.loading ?? true),
		failed: !known && (own?.failed ?? false),
		retry,
	};
}
