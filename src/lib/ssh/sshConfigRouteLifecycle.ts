import { t } from "@/lib/i18n";
import { errorMessage } from "@/lib/payloadGuards";
import { disposableListener } from "@/lib/platform/disposableListener";
import { listenWhenReady } from "@/lib/platform/tauriBridge";
import { resolveSshConfigAlias } from "@/lib/ssh/sshConfigAliasRoute";
import {
	readLearnedSshRoute,
	type SshConfigHostDraft,
	sameSshHostPlace,
} from "@/lib/ssh/sshConfigRegistration";
import {
	createSshHostDurably,
	recordLearnedSshRoute,
	type SshHostCredentialUpdate,
	type SshHostRegistrationResult,
	updateSshHostCredentialsDurably,
} from "@/lib/ssh/sshCredentialLifecycle";
import type { SshHostConfig } from "@/types";

/** Makes a Host saved before aliases were followed follow the one it came from.
 *  It is saved with the address the alias leads to, which `draft` carries, so
 *  its credentials stay with the machine they were saved for. */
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
			host: draft.host,
			port: draft.port,
			user: draft.user,
			knownHostsName: draft.knownHostsName,
			routeDigest: draft.routeDigest,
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
	// A password was typed for the server that was shown.
	if (password && address && !sameSshHostPlace(address, draft)) {
		throw new Error(t("ssh.hostDialog.changedDuringSave"));
	}
	const resolved = { ...draft, ...address };
	const registration = await createSshHostDurably(resolved, password);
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
			sshConfigRouteAdoptionUpdate(registration.host, resolved),
		),
		created: false,
	};
}

/** The app tells every window with this when a connection learns the route of
 *  a Host saved before Dure kept one. */
const SSH_ROUTE_LEARNED_EVENT = "dure://ssh/route-learned";

/** Saves each route a connection learns with the Host it is about, for the
 *  main window, which alone writes Hosts. Returns the stop. */
export function startLearnedSshRouteRecording(): () => void {
	return disposableListener(
		listenWhenReady<unknown>(SSH_ROUTE_LEARNED_EVENT, ({ payload }) => {
			const learned = readLearnedSshRoute(payload);
			if (!learned) return;
			// The digest itself is never logged.
			void recordLearnedSshRoute(learned).catch((error) =>
				console.error("[ssh route learned]", errorMessage(error)),
			);
		}),
	);
}
