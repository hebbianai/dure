import type { SshConfigHostDraft } from "@/lib/ssh/sshConfigRegistration";
import {
	createSshHostDurably,
	type SshHostCredentialUpdate,
	type SshHostRegistrationResult,
	updateSshHostCredentialsDurably,
} from "@/lib/ssh/sshCredentialLifecycle";
import type { SshHostConfig } from "@/types";

/** Makes a Host saved before aliases were followed follow the one it came from.
 *  One whose address or account differs was edited by the person, and stays
 *  where they pointed it. */
export function sshConfigRouteAdoptionUpdate(
	host: SshHostConfig,
	draft: SshConfigHostDraft,
): SshHostCredentialUpdate | undefined {
	if (
		host.followsSshConfig ||
		host.host !== draft.host ||
		host.port !== draft.port ||
		host.user !== draft.user
	) {
		return undefined;
	}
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
	if (registration.created) return registration;
	const adoption = sshConfigRouteAdoptionUpdate(registration.host, draft);
	if (!adoption) return registration;
	return {
		host: await updateSshHostCredentialsDurably(adoption),
		created: false,
	};
}
