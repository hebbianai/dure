import {
	BACKEND_FEATURES,
	backendSupports,
	sshConfigAliasRoute,
} from "@/lib/ipc";
import { errorMessage } from "@/lib/payloadGuards";
import {
	type SshHostAddress,
	sameSshHostAddress,
	sshConfigRoute,
} from "@/lib/ssh/sshConfigRegistration";
import type { SshHostConfig } from "@/types";

/** Where `ssh <alias>` goes now, as `ssh -G` says. A Host that follows the
 *  alias is saved with this address, and the backend refuses to connect once
 *  the alias leads anywhere else. Dure's own scan of the config is not enough:
 *  it cannot read a `Match` block or a wildcard `HostName`.
 *
 *  Throws for an alias that connections could not follow: one OpenSSH cannot
 *  resolve, one routed through a proxy this platform cannot run, or one the
 *  config lost since the Host was saved with `savedHost`. A backend that
 *  predates routes dials the saved address, so it has nothing to say. */
export async function resolveSshConfigAlias(
	alias: string,
	savedHost?: string,
): Promise<SshHostAddress | undefined> {
	if (!(await backendSupports(BACKEND_FEATURES.sshConfigAliasRoute))) {
		return undefined;
	}
	let report: Awaited<ReturnType<typeof sshConfigAliasRoute>>;
	try {
		report = await sshConfigAliasRoute(alias, savedHost);
	} catch (error) {
		throw Object.assign(new Error(errorMessage(error)), {
			code: "ssh_config_route_unavailable",
		});
	}
	if (report.refusal) {
		throw Object.assign(new Error(report.refusal), {
			code: "ssh_config_route_unsupported",
		});
	}
	return { host: report.host, port: report.port, user: report.user };
}

/** Whether connections reach a Host where it was saved. The alias of one that
 *  follows it may lead elsewhere by now, or nowhere. */
export async function leadsWhereSaved(host: SshHostConfig): Promise<boolean> {
	const { sshConfigAlias } = sshConfigRoute(host);
	if (!sshConfigAlias) return true;
	try {
		const address = await resolveSshConfigAlias(sshConfigAlias, host.host);
		return !address || sameSshHostAddress(address, host);
	} catch {
		return false;
	}
}
