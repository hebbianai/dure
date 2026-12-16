import { t } from "@/lib/i18n";
import {
	BACKEND_FEATURES,
	backendSupports,
	sshConfigAliasRoute,
} from "@/lib/ipc";
import {
	type SshHostPlace,
	sameSshHostAddress,
	sshConfigRoute,
} from "@/lib/ssh/sshConfigRegistration";
import type { SshHostConfig } from "@/types";

/** Where `ssh <alias>` goes now. */
export interface SshAliasDestination {
	readonly address: SshHostPlace;
	/** Whether connections to the saved Host go there. They do to another
	 *  address of the same machine, unless the Host logs in with a saved
	 *  password. Anything else waits until the person has saved the address. */
	readonly accepted: boolean;
}

/** Why an alias cannot be followed, in words for the person. What OpenSSH or
 *  the backend said goes to the log. */
function unfollowable(code: string, message: string, detail: unknown): Error {
	console.warn("[ssh config alias]", code, detail);
	return Object.assign(new Error(message), { code });
}

/** Where `ssh <alias>` goes now, as `ssh -G` says, and whether connections to
 *  the Host `saved` follow it there. Dure's own scan of the config is not
 *  enough: it cannot read a `Match` block or a wildcard `HostName`.
 *
 *  Throws for an alias that connections could not follow: one OpenSSH cannot
 *  resolve, one routed through a proxy this platform cannot run, or one the
 *  config lost since the Host was saved. A backend that predates routes dials
 *  the saved address, so it has nothing to say. */
export async function resolveSshConfigAlias(
	alias: string,
	saved?: SshHostPlace & Pick<SshHostConfig, "auth">,
): Promise<SshAliasDestination | undefined> {
	if (!(await backendSupports(BACKEND_FEATURES.sshConfigAliasRoute))) {
		return undefined;
	}
	let report: Awaited<ReturnType<typeof sshConfigAliasRoute>>;
	try {
		report = await sshConfigAliasRoute(alias, saved);
	} catch (error) {
		throw unfollowable(
			"ssh_config_route_unavailable",
			t("ssh.hostDialog.aliasUnresolved", { alias }),
			error,
		);
	}
	if (report.lost) {
		throw unfollowable(
			"ssh_config_alias_lost",
			t("ssh.hostDialog.aliasLost", { alias }),
			report.lost,
		);
	}
	if (report.refusal) {
		throw unfollowable(
			"ssh_config_route_unsupported",
			t("ssh.hostDialog.aliasUnsupported", {
				alias,
				route: report.route ?? "",
			}),
			report.refusal,
		);
	}
	const { host, port, user, knownHostsName, routeDigest, accepted } = report;
	return {
		address: {
			host,
			port,
			user,
			knownHostsName,
			...(routeDigest ? { routeDigest } : {}),
		},
		accepted,
	};
}

/** What differs between where the alias of a Host saved at `saved` leads
 *  `now` and where it led then, for an alias connections don't follow there:
 *  the address, the name of the machine there, or only the way the alias
 *  reaches it (a jump host, a proxy or the known_hosts files). A Host saved
 *  without a route has only the first two to compare. */
export function sshAliasChange(
	saved: SshHostPlace,
	now: SshHostPlace,
): "address" | "name" | "route" {
	if (!sameSshHostAddress(saved, now)) return "address";
	const sameName = saved.knownHostsName === now.knownHostsName;
	return sameName && saved.routeDigest !== undefined ? "route" : "name";
}

/** Whether Dure takes a command for the Host to where `ssh` would. `port` is
 *  one the person typed, which `ssh` uses whatever the config says. */
export async function canFollowAlias(
	host: SshHostConfig,
	port?: number,
): Promise<boolean> {
	const { sshConfigAlias } = sshConfigRoute(host);
	if (!sshConfigAlias) return true;
	try {
		const now = await resolveSshConfigAlias(sshConfigAlias, host);
		return (
			!now ||
			(now.accepted && (port === undefined || port === now.address.port))
		);
	} catch {
		return false;
	}
}
