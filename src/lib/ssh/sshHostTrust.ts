import {
	BACKEND_FEATURES,
	backendSupports,
	type SshHostKeyQuestion,
	type SshKeyCheck,
	type SshTrustedKeys,
	sshHostKeyCheck,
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

/** The key `host`'s server shows now and whether it is trusted. A check that
 *  fails is reported as unchecked, with why. */
export async function sshHostKeyCheckOf(
	host: SshHostConfig,
): Promise<SshKeyCheck | undefined> {
	try {
		return await askBackend(sshHostKeyCheck, host);
	} catch (error) {
		return {
			state: "unchecked",
			advice: "Dure could not check this Host's key.",
			detail: error instanceof Error ? error.message : String(error),
		};
	}
}
