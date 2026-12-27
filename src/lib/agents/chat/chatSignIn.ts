import { canSignInDirectory } from "@/lib/agents/backendSignIn";
import {
	providerDefaultRemoteLoginCmd,
	providerLoginCmd,
	supportsAccounts,
} from "@/lib/agents/providers";
import { PROVIDERS } from "@/lib/agents/providerCatalog";
import type { AccountChoice } from "@/lib/agents/registeredLoginAccounts";
import { t } from "@/lib/i18n";
import type { AccountProfile, Provider, SshHostConfig } from "@/types";

/** How a Chat pane signs its Agent's login in again: a command in a pane of
 * this computer, the sign-in dialog for a remote backend's named login in
 * `directory` there, or the provider's own sign-in in a terminal on the Host. */
export type ChatSignIn =
	| { readonly kind: "command"; readonly command: string }
	| { readonly kind: "backend"; readonly directory: string }
	| {
			readonly kind: "host_terminal";
			readonly host: SshHostConfig;
			readonly commandLine: string;
	  };

/**
 * How to sign the login an Agent runs on in again, where that login lives.
 * Undefined when it can't be told which login that is, so a sign-in never
 * lands in another one: an account this app no longer lists, a login of a
 * remote backend whose folder no ID of it names, or a Host this app does not
 * know.
 */
export function chatSignIn({
	provider,
	referenceId,
	localAccount,
	remote,
}: {
	provider: Provider;
	/** The login the Agent runs on; none for the provider's default. */
	referenceId: string | undefined;
	/** This computer's account with that ID, for an Agent on this computer. */
	localAccount: AccountProfile | undefined;
	/** Set for an Agent on another computer. */
	remote?: {
		readonly host: SshHostConfig | undefined;
		readonly backendProfileId: string | undefined;
		/** The folder of the login on that computer, as its backend names it. */
		readonly loginDirectory: string | undefined;
	};
}): ChatSignIn | undefined {
	if (!supportsAccounts(provider)) return undefined;
	if (!remote) {
		// An account this app no longer lists: its folder is unknown here, and a
		// sign-in without one would replace the provider's default login.
		if (referenceId && !localAccount) return undefined;
		return { kind: "command", command: providerLoginCmd(provider, localAccount) };
	}
	if (!referenceId) {
		return remote.host
			? {
					kind: "host_terminal",
					host: remote.host,
					commandLine: providerDefaultRemoteLoginCmd(provider),
				}
			: undefined;
	}
	const { backendProfileId, loginDirectory } = remote;
	return backendProfileId &&
		PROVIDERS[provider].backendSignIn &&
		canSignInDirectory(provider, loginDirectory)
		? { kind: "backend", directory: loginDirectory }
		: undefined;
}

/** What the sign-in's terminal is called, wherever it opens. The provider's
 * default login goes by "Default". */
export function signInTitle(
	provider: Provider,
	name: string | undefined,
	hostName?: string,
): string {
	const title = t("common.loginWithName", {
		provider: PROVIDERS[provider].label,
		name: name ?? t("common.default"),
	});
	return hostName ? `${title} · ${hostName}` : title;
}

/** The sign-in's button: whose login it signs in, and on which computer when
 * that is not this one. The provider's default login goes by its provider. */
export function chatSignInLabel(
	provider: Provider,
	account: Pick<AccountChoice, "name"> | undefined,
	hostName: string | undefined,
): string {
	const name = account?.name ?? PROVIDERS[provider].label;
	return hostName
		? t("agents.chat.recovery.signInToOn", { account: name, host: hostName })
		: t("agents.chat.recovery.signInTo", { account: name });
}
