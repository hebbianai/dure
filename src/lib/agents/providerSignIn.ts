import { clearLoginIdentityCache } from "@/lib/agents/loginIdentity";
import {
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
import type { AccountProfile, Provider } from "@/types";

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

/**
 * Opens the provider's own sign-in for one login in the active Space: an
 * account profile, or the provider's default login without `account`. The
 * pane runs the provider CLI against that login's directory, where Runs and
 * the backend read it, and closes once the sign-in succeeds; a failed one
 * stays open to read. Brings the active Space forward when Work is in front,
 * and refreshes the provider's account usage once sign-in exits cleanly.
 * False when no Space is open to hold the pane.
 */
export function openProviderSignIn(
	provider: Provider,
	name: string,
	account?: AccountProfile,
): boolean {
	return openCommandInActiveSpace({
		title: t("common.loginWithName", { name }),
		command: providerLoginCmd(provider, account),
		closeOnSuccess: true,
		onExit: (receipt) => {
			if (receipt.exitCode === 0) noteProviderSignedIn(provider, account);
		},
	});
}

/**
 * Removes an account whose sign-in Dure keeps in its folder
 * (`providerAccountRemoveCmd`) in a pane of the active Space: the backend
 * signs it out, then deletes the folder with its sign-in. The pane closes once
 * that succeeds; a failed one stays open to read. False when the provider's
 * accounts are not removed this way or no Space is open.
 */
export function openProviderAccountRemoval(account: AccountProfile): boolean {
	const command = providerAccountRemoveCmd(account);
	if (!command) return false;
	return openCommandInActiveSpace({
		title: t("common.removeWithName", { name: account.name }),
		command,
		closeOnSuccess: true,
	});
}
