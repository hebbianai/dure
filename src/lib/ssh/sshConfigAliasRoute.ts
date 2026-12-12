import { t } from "@/lib/i18n";
import {
	BACKEND_FEATURES,
	backendSupports,
	sshConfigAliasRoute,
} from "@/lib/ipc";
import {
	followsAliasFreely,
	type SshHostAddress,
	sameSshHostAddress,
	sshConfigRoute,
} from "@/lib/ssh/sshConfigRegistration";
import type { SshHostConfig } from "@/types";

/** Where `ssh <alias>` goes now. */
export interface SshAliasDestination {
	readonly address: SshHostAddress;
	/** The config gives the alias no address of its own, so it may have lost
	 *  the rest as well. */
	readonly ownName: boolean;
}

/** Why an alias cannot be followed, in words for the person. What OpenSSH or
 *  the backend said goes to the log. */
function unfollowable(code: string, message: string, detail: unknown): Error {
	console.warn("[ssh config alias]", code, detail);
	return Object.assign(new Error(message), { code });
}

/** Where `ssh <alias>` goes now, as `ssh -G` says. Dure's own scan of the
 *  config is not enough: it cannot read a `Match` block or a wildcard
 *  `HostName`.
 *
 *  Throws for an alias that connections could not follow: one OpenSSH cannot
 *  resolve, one routed through a proxy this platform cannot run, or one the
 *  config lost since the Host was saved with `savedHost`. A backend that
 *  predates routes dials the saved address, so it has nothing to say. */
export async function resolveSshConfigAlias(
	alias: string,
	savedHost?: string,
): Promise<SshAliasDestination | undefined> {
	if (!(await backendSupports(BACKEND_FEATURES.sshConfigAliasRoute))) {
		return undefined;
	}
	let report: Awaited<ReturnType<typeof sshConfigAliasRoute>>;
	try {
		report = await sshConfigAliasRoute(alias, savedHost);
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
	const { host, port, user, ownName } = report;
	return { address: { host, port, user }, ownName };
}

/** Whether connections wait until the person has saved where the Host's alias
 *  leads now. The backend refuses them by the same rule. */
export function mustAcceptAddress(
	host: Parameters<typeof followsAliasFreely>[0] & SshHostAddress,
	{ address, ownName }: SshAliasDestination,
): boolean {
	return (
		(ownName || !followsAliasFreely(host)) && !sameSshHostAddress(address, host)
	);
}

/** Whether a connection to the Host gets as far as its alias goes. */
export async function canFollowAlias(host: SshHostConfig): Promise<boolean> {
	const { sshConfigAlias } = sshConfigRoute(host);
	if (!sshConfigAlias) return true;
	try {
		const now = await resolveSshConfigAlias(sshConfigAlias, host.host);
		return !now || !mustAcceptAddress(host, now);
	} catch {
		return false;
	}
}
