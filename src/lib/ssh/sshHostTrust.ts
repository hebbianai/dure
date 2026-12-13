import {
	BACKEND_FEATURES,
	backendSupports,
	hostToOpts,
	type SshConnectOpts,
	type SshKeyCheck,
	type SshTrustedKeys,
	sshHostKeyCheck,
	sshHostTrustedKeys,
} from "@/lib/ipc";
import type { SshHostConfig } from "@/types";

/** Where a question about `host`'s key goes. Nothing logs in to answer it, so
 *  it carries none of the Host's secrets. */
function keyTarget(host: SshHostConfig): SshConnectOpts {
	const { secretId: _secretId, password: _password, ...target } = hostToOpts(host);
	return target;
}

/** `ask` about `host`, or undefined from an app backend that can't answer. */
async function askBackend<T>(
	ask: (target: SshConnectOpts) => Promise<T>,
	host: SshHostConfig,
): Promise<T | undefined> {
	if (!(await backendSupports(BACKEND_FEATURES.sshHostTrust))) return undefined;
	return ask(keyTarget(host));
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
			advice: error instanceof Error ? error.message : String(error),
		};
	}
}
