import {
	BACKEND_FEATURES,
	backendSupports,
	type SshGivenKeyCheck,
	type SshHostKeyQuestion,
	type SshKeyCheck,
	type SshTrustedKeys,
	sshHostKeyCheck,
	sshHostKeyGiven,
	sshHostKeysForget,
	sshHostTrustedKeys,
} from "@/lib/ipc";
import { sshConfigRoute } from "@/lib/ssh/sshConfigRegistration";
import type { SshHostConfig } from "@/types";

/** A question about `host`'s key: where it is and how it is reached. Nothing
 *  logs in to answer it, so it carries nothing the Host logs in with. */
function keyQuestion(host: SshHostConfig): SshHostKeyQuestion {
	return {
		host: host.host,
		port: host.port,
		user: host.user,
		auth: host.auth,
		...sshConfigRoute(host),
	};
}

/** Takes back the keys accepted in Dure for the Host `hostId`, before it is
 *  `removed` or dialled at another place. An app that keeps no such keys has
 *  none to take back. */
export async function takeBackSshHostKeys(
	hostId: string,
	{ removed }: { removed: boolean },
): Promise<number> {
	if (!(await backendSupports(BACKEND_FEATURES.sshHostAcceptedKeys))) return 0;
	return await sshHostKeysForget(hostId, removed);
}

/** `ask` about `host`, or undefined from an app backend that can't answer. */
async function askBackend<T>(
	ask: (question: SshHostKeyQuestion) => Promise<T>,
	host: SshHostConfig,
): Promise<T | undefined> {
	if (!(await backendSupports(BACKEND_FEATURES.sshHostTrust))) return undefined;
	return ask(keyQuestion(host));
}

/** The keys OpenSSH trusts for `host` where its connections look them up, or
 *  why there are none. */
export const sshHostTrustedKeysOf = (
	host: SshHostConfig,
): Promise<SshTrustedKeys | undefined> => askBackend(sshHostTrustedKeys, host);

/** The key `host`'s server shows now and whether it is trusted. With a
 *  `fingerprint` given on the command line, the key is trusted from now on
 *  where it matches as a first key for its name; an app that can't take one
 *  says so rather than checking without it. A check that fails is reported
 *  as unchecked, with why. */
export async function sshHostKeyCheckOf(
	host: SshHostConfig,
	fingerprint?: string,
): Promise<SshKeyCheck | SshGivenKeyCheck | undefined> {
	try {
		if (fingerprint === undefined) {
			return await askBackend(sshHostKeyCheck, host);
		}
		if (!(await backendSupports(BACKEND_FEATURES.sshHostGivenKey))) {
			throw Object.assign(
				new Error("This Dure app can't take a host key fingerprint."),
				{ code: "ssh_host_fingerprint_unsupported" },
			);
		}
		// The Host's ID is written beside a key it accepts.
		return await sshHostKeyGiven(
			{ ...keyQuestion(host), hostId: host.id },
			fingerprint,
		);
	} catch (error) {
		if (
			error &&
			typeof error === "object" &&
			"code" in error &&
			error.code === "ssh_host_fingerprint_unsupported"
		)
			throw error;
		const detail = error instanceof Error ? error.message : String(error);
		const unchecked = {
			state: "unchecked" as const,
			advice: "Dure could not check this Host's key.",
			detail,
		};
		return fingerprint === undefined
			? unchecked
			: {
					...unchecked,
					given: {
						fingerprint,
						outcome: "refused",
						advice: "Dure could not check this Host's key, so nothing was trusted.",
					},
				};
	}
}
