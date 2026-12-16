import { t } from "@/lib/i18n";
import {
	BACKEND_FEATURES,
	backendSupports,
	sshConfigAliasRoute,
} from "@/lib/ipc";
import {
	type SshHostAddress,
	type SshHostPlace,
	sameSshHostAddress,
	sshConfigRoute,
} from "@/lib/ssh/sshConfigRegistration";
import type { SshHostConfig } from "@/types";

/** What differs in how an alias reaches the address and machine a Host was
 *  saved with, when only that does: another ProxyJump or ProxyCommand, none
 *  any more, or other known_hosts files. */
export type SshRouteChange = NonNullable<
	Awaited<ReturnType<typeof sshConfigAliasRoute>>["routeChange"]
>;

/** Where `ssh <alias>` goes now. */
export interface SshAliasDestination {
	readonly address: SshHostPlace;
	/** For a saved Host, what differs in the way there, if only that does. */
	readonly routeChange?: SshRouteChange;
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
	const { host, port, user, knownHostsName, routeDigest, routeChange, accepted } =
		report;
	return {
		address: {
			host,
			port,
			user,
			knownHostsName,
			...(routeDigest ? { routeDigest } : {}),
		},
		...(routeChange ? { routeChange } : {}),
		accepted,
	};
}

/** What differs between where the alias of a Host saved at `saved` leads
 *  `now` and where it led then, for an alias connections don't follow there:
 *  the address, only the way there (as the backend tells it), or else the
 *  name of the machine there. */
export function sshAliasChange(
	saved: SshHostAddress,
	now: SshAliasDestination,
): "address" | "name" | SshRouteChange {
	if (!sameSshHostAddress(saved, now.address)) return "address";
	return now.routeChange ?? "name";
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
