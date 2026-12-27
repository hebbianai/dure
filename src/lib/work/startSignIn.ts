import { observeBackendLogins, refreshBackendLogins } from "@/lib/agents/backendLoginRegistry";
import { loginAccount } from "@/lib/agents/agentLaunchCredential";
import { chatSignIn, chatSignInLabel, signInTitle, type ChatSignIn } from "@/lib/agents/chat/chatSignIn";
import { rereadLoginIdentity } from "@/lib/agents/loginIdentity";
import { PROVIDERS } from "@/lib/agents/providerCatalog";
import { registeredLoginChoice, registeredLoginDirectory } from "@/lib/agents/registeredLoginAccounts";
import { createRemoteHmuxShellSession } from "@/lib/hmux/remote/remoteHmuxTerminalSession";
import { t } from "@/lib/i18n";
import { accountLoginIdentity, antigravitySetupCommand, hmux } from "@/lib/ipc";
import { resolveDureBackendSshHost } from "@/lib/ipc/dureBackendRoute";
import { isDureBackendProfileIdV1 } from "@/lib/ipc/dureProtocolIdentity";
import type { FailedStart } from "@/lib/work/failedStart";
import { createPersonalTerminalOwnerId } from "@/lib/work/workPersonalTerminal";
import { createHmuxStandaloneShellSession } from "@/lib/workspace/dock/standaloneShellTerminal";
import type { AccountProfile, SshHostConfig } from "@/types";

/** Resolve only the Run's own login, never the active project or the last account used. */
export function startSignIn(
	start: FailedStart,
	profile: string,
	accounts: readonly AccountProfile[],
	hosts: readonly SshHostConfig[],
) {
	if (!start.login || (start.onlyRemove && !start.unlisted) || profile !== start.authority.profileId) return;
	const { provider, referenceId } = start.login;
	const remote = start.authority.target.source === "ssh";
	if (remote && !isDureBackendProfileIdV1(profile)) return;
	const account = !remote && referenceId
		? loginAccount(provider, referenceId, accounts, false)
		: undefined;
	let host: SshHostConfig | undefined;
	if (remote) {
		try {
			host = resolveDureBackendSshHost(start.authority, hosts, (code) => { throw new Error(code); });
		} catch {
			// Only a named login can be reached through the backend alone.
			if (!referenceId) return;
		}
	}
	const action = chatSignIn({
		provider,
		referenceId,
		localAccount: account,
		remote: remote ? {
			host,
			backendProfileId: profile,
			loginDirectory: referenceId && registeredLoginDirectory(provider, referenceId),
		} : undefined,
	});
	if (!action) return;
	const named = account ?? (referenceId
		? registeredLoginChoice(provider, referenceId)
		: { name: `${PROVIDERS[provider].label} · ${t("common.default")}` });
	const server = host?.name || profile;
	return {
		action,
		label: chatSignInLabel(provider, named, remote ? server : undefined),
		title: signInTitle(provider, referenceId ? named.name : undefined, remote ? server : undefined),
		login: { profileId: profile, provider, server, account: named.name },
	};
}

/** Only the failed Run's own login can retire its question. A missing
 * reading says nothing, and an SSH login is never checked on this computer. */
export async function childNeedsSignIn(
	start: FailedStart,
	accounts: readonly AccountProfile[],
	hosts: readonly SshHostConfig[],
): Promise<boolean> {
	if (!start.login || !start.unlisted) return false;
	const { profile } = start.unlisted;
	if (!startSignIn(start, profile, accounts, hosts)) return false;
	const { provider, referenceId } = start.login;
	if (start.authority.target.source === "ssh") {
		// The backend observes registered logins only. It cannot report
		// the provider's default login, so wait for the row's sign-in.
		if (!referenceId) return true;
		const registry = await observeBackendLogins(start.authority, provider, start.unlisted.sinceMs);
		const login = registry?.profiles.find((entry) => entry.referenceId === referenceId);
		const reading = login && registry?.logins?.get(login.credentialGeneration);
		return reading?.signedIn !== true;
	}
	const account = referenceId ? loginAccount(provider, referenceId, accounts, false) : undefined;
	const identity = await accountLoginIdentity(provider, account?.dir).catch(() => undefined);
	// An unknown local identity cannot confirm that the sign-in worked.
	return identity?.status !== "authenticated";
}

const END_ATTEMPTS = 6;

export type SignInAction = ChatSignIn
	| { readonly kind: "antigravity_setup"; readonly directory: string };

/** A one-shot terminal owned solely by this click, even if closed during creation. */
export async function openStartSignIn(action: Exclude<SignInAction, { kind: "backend" }>) {
	const ownerId = createPersonalTerminalOwnerId();
	if (action.kind === "host_terminal") {
		const shell = await createRemoteHmuxShellSession({
			// Typed into a shell, which ends with a command that worked. After one
			// that failed it stays to be read.
			hostId: action.host.id, ownerId, commandLine: `${action.commandLine} && exit`,
		});
		return { ownerId, sessionId: shell.session.sessionId, binding: shell.binding, close: shell.depart };
	}
	const commandLine = action.kind === "antigravity_setup"
		? await antigravitySetupCommand(action.directory)
		: action.command;
	if (!commandLine) {
		if (action.kind === "antigravity_setup") {
			// A login can change between displaying the row and opening its shell.
			rereadLoginIdentity("antigravity", action.directory);
			void refreshBackendLogins("local", "antigravity");
		}
		throw new Error(t("agents.accountCheck.loginUnreadable"));
	}
	const shell = await createHmuxStandaloneShellSession({ commandLine });
	const { sessionId, workspaceId } = shell.created;
	const end = () => hmux.terminateStandalone(sessionId, workspaceId);
	return {
		ownerId, sessionId, binding: shell.binding,
		// A sign-in takes most of the 3 s one call waits for it to end, and
		// longer on a busy disk. Asked again once it has ended, the call
		// answers at once; only one that never does is worth saying.
		close: async () => {
			for (let left = END_ATTEMPTS - 1; left > 0; left--) {
				try {
					return await end();
				} catch {}
			}
			return end();
		},
	};
}
