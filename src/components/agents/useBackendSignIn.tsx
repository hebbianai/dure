import { type ReactNode, useState } from "react";
import {
	BackendSignInDialog,
	type BackendSignInDialogTarget,
} from "@/components/agents/BackendSignInDialog";
import { accountChoiceLabel } from "@/lib/agents/agentAccountChoices";
import { canSignInDirectory } from "@/lib/agents/backendSignIn";
import type { AccountChoice } from "@/lib/agents/registeredLoginAccounts";
import { PROVIDERS, type Provider } from "@/types";

/** Signing accounts in on a remote backend, as an accounts list offers it. */
export interface BackendSignInActions {
	add(): void;
	/** Signs `account` in again; undefined unless it is signed out there and
	 * its folder is known, so a sign-in never lands in another account. */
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
				loginDirectory(id: string): string | undefined;
		  }
		| undefined;
	server: string | undefined;
	accounts: readonly AccountChoice[];
	onSignedIn?: () => void;
}): { readonly actions?: BackendSignInActions; readonly dialog: ReactNode } {
	const [target, setTarget] = useState<BackendSignInDialogTarget>();
	const dialog = target && (
		<BackendSignInDialog
			target={target}
			onSignedIn={onSignedIn}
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
		actions: {
			add: () => open(),
			again: (account) => {
				if (account.reading?.signedIn !== false) return undefined;
				const directory = backend.loginDirectory(account.id);
				return canSignInDirectory(provider, directory)
					? () => open({ name: accountChoiceLabel(account), directory })
					: undefined;
			},
		},
	};
}
