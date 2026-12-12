import { t } from "@/lib/i18n";
import {
	mustAcceptAddress,
	resolveSshConfigAlias,
} from "@/lib/ssh/sshConfigAliasRoute";
import {
	followsAliasFreely,
	type SshConfigHostDraft,
	sameSshHostAddress,
	sshConfigRoute,
} from "@/lib/ssh/sshConfigRegistration";
import {
	createSshHostDurably,
	type SshHostCredentialUpdate,
	type SshHostRegistrationResult,
	saveFollowedSshHostAddress,
	updateSshHostCredentialsDurably,
} from "@/lib/ssh/sshCredentialLifecycle";
import type { SshHostConfig } from "@/types";

/** Makes a Host saved before aliases were followed follow the one it came from.
 *  It is saved with the address the alias leads to, so its credentials stay
 *  with the machine they were saved for. */
export function sshConfigRouteAdoptionUpdate(
	host: SshHostConfig,
	draft: SshConfigHostDraft,
): SshHostCredentialUpdate {
	return {
		expected: host,
		next: {
			name: host.name,
			sshConfigAlias: draft.sshConfigAlias,
			followsSshConfig: true,
			host: host.host,
			port: host.port,
			user: host.user,
			auth: host.auth,
			keyPath: host.keyPath,
		},
	};
}

/** Registers an SSH config alias as a Host that follows it, saved with the
 *  address its connections go to, whatever the draft was read from. */
export async function registerSshConfigHostDurably(
	draft: SshConfigHostDraft,
	password?: string,
): Promise<SshHostRegistrationResult> {
	const address = (await resolveSshConfigAlias(draft.sshConfigAlias))?.address;
	// A password was typed for the address that was shown.
	if (password && address && !sameSshHostAddress(address, draft)) {
		throw new Error(t("ssh.hostDialog.changedDuringSave"));
	}
	const registration = await createSshHostDurably(
		{ ...draft, ...address },
		password,
	);
	// Without an answer a Host saved earlier is dialled as it was saved.
	if (
		registration.created ||
		registration.host.followsSshConfig ||
		!address
	) {
		return registration;
	}
	return {
		host: await updateSshHostCredentialsDurably(
			sshConfigRouteAdoptionUpdate(registration.host, draft),
		),
		created: false,
	};
}

/** Saves, and so shows, where the aliases of `hosts` lead now, for those that
 *  go there without asking. An alias that cannot be followed keeps the address
 *  it was saved with, and the connection says why. */
export async function refreshFollowedSshHosts(
	hosts: readonly SshHostConfig[],
): Promise<void> {
	await Promise.all(
		hosts.filter(followsAliasFreely).map(async (host) => {
			const { sshConfigAlias } = sshConfigRoute(host);
			if (!sshConfigAlias) return;
			const now = await resolveSshConfigAlias(sshConfigAlias, host.host).catch(
				() => undefined,
			);
			if (
				now &&
				!sameSshHostAddress(now.address, host) &&
				!mustAcceptAddress(host, now)
			) {
				await saveFollowedSshHostAddress(host.id, sshConfigAlias, now.address);
			}
		}),
	);
}
