import {
	resolveSshConfigAlias,
	type SshHostAddress,
	sameSshHostAddress,
} from "@/lib/ssh/sshConfigAliasRoute";
import type { SshConfigHostDraft } from "@/lib/ssh/sshConfigRegistration";
import {
	createSshHostDurably,
	type SshHostCredentialUpdate,
	type SshHostRegistrationResult,
	updateSshHostCredentialsDurably,
} from "@/lib/ssh/sshCredentialLifecycle";
import type { SshHostConfig } from "@/types";

/** Makes a Host saved before aliases were followed follow the one it came from,
 *  which leads to `address`. One saved with another address or account was
 *  edited by the person, or the alias has changed since, and it stays where it
 *  was pointed: its saved password is for that machine. */
export function sshConfigRouteAdoptionUpdate(
	host: SshHostConfig,
	draft: SshConfigHostDraft,
	address: SshHostAddress | undefined,
): SshHostCredentialUpdate | undefined {
	if (!address || !sameSshHostAddress(host, address)) return undefined;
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

export async function registerSshConfigHostDurably(
	draft: SshConfigHostDraft,
	password?: string,
): Promise<SshHostRegistrationResult> {
	const registration = await createSshHostDurably(draft, password);
	if (registration.created || registration.host.followsSshConfig) {
		return registration;
	}
	// The Host works as it was saved, also while its alias cannot be followed.
	const address = await resolveSshConfigAlias(draft.sshConfigAlias).catch(
		() => undefined,
	);
	const adoption = sshConfigRouteAdoptionUpdate(
		registration.host,
		draft,
		address,
	);
	if (!adoption) return registration;
	return {
		host: await updateSshHostCredentialsDurably(adoption),
		created: false,
	};
}
