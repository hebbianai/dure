import { refreshBackendLogins } from "@/lib/agents/backendLoginRegistry";
import { canSignInDirectory } from "@/lib/agents/backendSignIn";
import { signInTitle } from "@/lib/agents/chat/chatSignIn";
import { clearLoginIdentityCache } from "@/lib/agents/loginIdentity";
import {
	providerAccountDirectoryName,
	providerAccountRemoveCmd,
	providerLoginCmd,
} from "@/lib/agents/providers";
import { t } from "@/lib/i18n";
import { isCheckedProvider } from "@/lib/usage/accountUsageProfiles";
import { refreshProviderUsage } from "@/lib/usage/providerUsageRefresh";
import { getDockview } from "@/lib/workspace/dock/dockRegistry";
import {
	type OpenCommandTerminalOptions,
	openCommandTerminalOn,
	openCommandTerminalPanel,
} from "@/lib/workspace/dock/openCommandTerminal";
import { useStore } from "@/store";
import { type AccountProfile, PROVIDERS, type Provider } from "@/types";

/** Opens a command pane in the active Space and reveals Spaces in front of
 * Work so the pane is immediately visible to the person who asked for it. */
function openCommandInActiveSpace(
	options: OpenCommandTerminalOptions,
): boolean {
	const state = useStore.getState();
	const api = getDockview(state.activeSpaceId);
	if (api) {
		openCommandTerminalOn(api, options);
		state.setActiveSpace(state.activeSpaceId, "reveal");
		return true;
	}
	if (!state.spaces.some((space) => space.id === state.activeSpaceId)) {
		return false;
	}
	openCommandTerminalPanel(state.activeSpaceId, options);
	return true;
}

/** After a sign-in to one login worked: its identity and usage are read anew. */
export function noteProviderSignedIn(
	provider: Provider,
	account?: AccountProfile,
): void {
	clearLoginIdentityCache(provider, account?.dir);
	if (isCheckedProvider(provider)) {
		void refreshProviderUsage(provider, useStore.getState().accounts).catch(
			() => {},
		);
	}
}

/** The provider's own sign-in for one login: an account profile, or the
 * provider's default login without `account`. Managed accounts whose sign-in
 * runs through Dure's backend (`accountsThroughDure` + `backendSignIn`) use
 * the native backend sign-in dialog on the local backend; every other login
 * runs the provider CLI against that login's directory. */
export function providerSignIn(
	provider: Provider,
	name: string,
	account?: AccountProfile,
	first = false,
) {
	const onSignedIn = () => noteProviderSignedIn(provider, account);
	if (
		account &&
		PROVIDERS[provider].accountsThroughDure &&
		PROVIDERS[provider].backendSignIn
	) {
		const directory = providerAccountDirectoryName(account);
		if (canSignInDirectory(provider, directory)) {
			return {
				label: signInTitle(provider, name),
				action: { kind: "backend" as const, directory },
				login: {
					profileId: "local",
					provider,
					account: name,
				},
				onSignedIn,
			};
		}
	}
	return {
		label: signInTitle(provider, name),
		action: {
			kind: "command" as const,
			command: providerLoginCmd(provider, account, first),
		},
		onSignedIn,
		onTerminalClose: !account && PROVIDERS[provider].accountsThroughDure
			? () => void refreshBackendLogins("local", provider)
			: undefined,
	};
}

/** Only the default login runs plain agy. A named login must be resolved
 * locally by the same account adapter that signs it in. */
export function antigravitySetup(label: string, account?: AccountProfile) {
	return {
		label,
		setup: true,
		action: account
			? { kind: "antigravity_setup" as const, directory: account.dir }
			: { kind: "command" as const, command: providerLoginCmd("antigravity") },
		onTerminalClose: () => void refreshBackendLogins("local", "antigravity"),
	};
}

/** Sign-in target for a provider's default login or a local account ID,
 * matching Settings → Agents and invoking `onSignedIn` after login completes. */
export function providerCatalogSignIn(
	provider: Provider,
	accountId?: string,
	onSignedIn?: () => void,
) {
	const account = accountId
		? useStore.getState().accounts.find((candidate) => candidate.id === accountId)
		: undefined;
	const name = account?.name ?? t("agents.quickDispatch.defaultAccount");
	const target = providerSignIn(provider, name, account);
	return {
		...target,
		onSignedIn: () => {
			target.onSignedIn();
			onSignedIn?.();
		},
	};
}

/**
 * Opens the provider's sign-in command in the active Space, for an agent's
 * pane there. The pane closes once the sign-in succeeds; a failed one stays
 * open to read. Brings the active Space forward when Work is in front. False
 * when no Space is open to hold the pane.
 */
export function openProviderSignIn(
	provider: Provider,
	name: string,
	account?: AccountProfile,
): boolean {
	return openCommandInActiveSpace({
		title: signInTitle(provider, name),
		command: providerLoginCmd(provider, account),
		closeOnSuccess: true,
		onExit: (receipt) => {
			if (receipt.exitCode === 0) noteProviderSignedIn(provider, account);
		},
	});
}

/** Removes an account whose sign-in Dure keeps in its folder
 * (`providerAccountRemoveCmd`): the backend signs it out, then deletes the
 * folder with its sign-in. None when the provider's accounts are not removed
 * this way. */
export function providerAccountRemoval(account: AccountProfile) {
	const command = providerAccountRemoveCmd(account);
	return command === undefined
		? undefined
		: {
				label: t("common.removeWithName", {
					provider: PROVIDERS[account.provider].label,
					name: account.name,
				}),
				action: { kind: "command" as const, command },
				// The app no longer lists the account by then.
				finishesAlone: true,
			};
}
