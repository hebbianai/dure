import { type ReactNode, useState } from "react";
import {
	BackendSignInDialog,
	type BackendSignInDialogTarget,
} from "@/components/agents/BackendSignInDialog";
import { accountChoiceLabel } from "@/lib/agents/agentAccountChoices";
import { canSignInDirectory } from "@/lib/agents/backendSignIn";
import type { AccountChoice } from "@/lib/agents/registeredLoginAccounts";
import { isLoginExpiringSoon } from "@/lib/usage/signedOutDetail";
import { PROVIDERS, type Provider } from "@/types";

/** Signing accounts in on a remote backend, as an accounts list offers it. */
export interface BackendSignInActions {
	add(): void;
	/** Signs `account` in again; undefined unless it is signed out or ending
	 * within a week there and its folder is known, so a sign-in never lands in
	 * another account. */
	again(account: AccountChoice): (() => void) | undefined;
}

/** What a list of a remote backend's accounts offers to sign in there, and
 * the dialog it opens. The list's surface renders the dialog, which outlives
 * the menu that opened it. */
export function useBackendSignIn({
	provider,
	backend,
	server,
	accounts,
	onSignedIn,
}: {
	provider: Provider;
	/** The remote backend whose accounts these are; none on this computer. */
	backend:
		| {
				readonly profileId: string;
				/** The folder of one of `accounts`; none where they are only added. */
				loginDirectory?(id: string): string | undefined;
		  }
		| undefined;
	server: string | undefined;
	accounts: readonly AccountChoice[];
	/** `account` is the one signed in again; none for a new one. */
	onSignedIn?: (account: BackendSignInDialogTarget["account"]) => void;
}): {
	readonly actions?: BackendSignInActions;
	/** Signs in at once: `account` again, or a new one. */
	readonly open?: (account?: BackendSignInDialogTarget["account"]) => void;
	readonly dialog: ReactNode;
} {
	const [target, setTarget] = useState<BackendSignInDialogTarget>();
	const dialog = target && (
		<BackendSignInDialog
			target={target}
			onSignedIn={() => onSignedIn?.(target.account)}
			onClose={() => setTarget(undefined)}
		/>
	);
	if (!backend || !PROVIDERS[provider].backendSignIn) return { dialog };
	const open = (account?: BackendSignInDialogTarget["account"]) =>
		setTarget({
			profileId: backend.profileId,
			server: server ?? backend.profileId,
			provider,
			account,
			accounts,
		});
	return {
		dialog,
		open,
		actions: {
			add: () => open(),
			again: (account) => {
				if (
					account.reading?.signedIn !== false &&
					!isLoginExpiringSoon(account.reading?.loginExpiresAtMs)
				) {
					return undefined;
				}
				const directory = backend.loginDirectory?.(account.id);
				return canSignInDirectory(provider, directory)
					? () => open({ name: accountChoiceLabel(account), directory })
					: undefined;
			},
		},
	};
}
