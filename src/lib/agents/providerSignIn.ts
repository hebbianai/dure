import {
	providerAccountRemoveCmd,
	providerLoginCmd,
} from "@/lib/agents/providers";
import { t } from "@/lib/i18n";
import { getDockview } from "@/lib/workspace/dock/dockRegistry";
import { openCommandTerminalOn } from "@/lib/workspace/dock/openCommandTerminal";
import { useStore } from "@/store";
import type { AccountProfile, Provider } from "@/types";

/**
 * Opens the provider's own sign-in for one login in the active Space: an
 * account profile, or the provider's default login without `account`. The
 * pane runs the provider CLI against that login's directory, where Runs and
 * the backend read it, and closes once the sign-in succeeds; a failed one
 * stays open to read. False when no Space is open to hold the pane.
 */
export function openProviderSignIn(
	provider: Provider,
	name: string,
	account?: AccountProfile,
): boolean {
	const api = getDockview(useStore.getState().activeSpaceId);
	if (!api) return false;
	openCommandTerminalOn(api, {
		title: t("common.loginWithName", { name }),
		command: providerLoginCmd(provider, account),
		closeOnSuccess: true,
	});
	return true;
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
	const api = getDockview(useStore.getState().activeSpaceId);
	if (!command || !api) return false;
	openCommandTerminalOn(api, {
		title: t("common.removeWithName", { name: account.name }),
		command,
		closeOnSuccess: true,
	});
	return true;
}
