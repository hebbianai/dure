import { t } from "@/lib/i18n";
import {
	BACKEND_FEATURES,
	backendSupports,
	type SshAliasProxy,
	sshConfigAliasRoute,
} from "@/lib/ipc";
import {
	type SshHostAddress,
	type SshHostPlace,
	sameSshHostAddress,
	sshConfigRoute,
	sshHostAddressText,
} from "@/lib/ssh/sshConfigRegistration";
import type { SshHostConfig } from "@/types";

/** Where `ssh <alias>` goes now. */
export interface SshAliasDestination {
	readonly address: SshHostPlace;
	/** Whether connections to the saved Host go there. They do to another
	 *  address of the same machine, unless the Host logs in with a saved
	 *  password. Anything else waits until the person has saved the address. */
	readonly accepted: boolean;
	/** The proxy on the way, or null for a direct route. */
	readonly proxy: SshAliasProxy | null;
}

/** Where `ssh <alias>` goes, as `ssh -G` says: a destination connections can
 *  follow, or why they cannot. `detail` is what OpenSSH or the backend said,
 *  for the log. */
export type SshAliasRoute =
	| { readonly kind: "follows"; readonly destination: SshAliasDestination }
	/** OpenSSH could not resolve it. */
	| { readonly kind: "unresolved"; readonly detail: unknown }
	/** The config lost the alias the Host was saved with. */
	| { readonly kind: "lost"; readonly detail: string }
	/** This platform cannot follow its proxy. */
	| {
			readonly kind: "refused";
			readonly address: SshHostAddress;
			readonly proxy: SshAliasProxy | null;
			readonly detail: string;
	  };

/** Where `ssh <alias>` goes now, and whether connections to the Host `saved`
 *  follow it there. Dure's own scan of the config is not enough: it cannot
 *  read a `Match` block or a wildcard `HostName`. A backend that predates
 *  routes dials the saved address, so it has nothing to say. Never throws. */
export async function readSshConfigAliasRoute(
	alias: string,
	saved?: SshHostPlace & Pick<SshHostConfig, "auth">,
): Promise<SshAliasRoute | undefined> {
	if (!(await backendSupports(BACKEND_FEATURES.sshConfigAliasRoute))) {
		return undefined;
	}
	let report: Awaited<ReturnType<typeof sshConfigAliasRoute>>;
	try {
		report = await sshConfigAliasRoute(alias, saved);
	} catch (detail) {
		return { kind: "unresolved", detail };
	}
	const { host, port, user, knownHostsName, accepted, lost, proxy, refusal } =
		report;
	if (lost) return { kind: "lost", detail: lost };
	if (refusal) {
		return { kind: "refused", address: { host, port, user }, proxy, detail: refusal };
	}
	const address = { host, port, user, knownHostsName };
	return { kind: "follows", destination: { address, accepted, proxy } };
}

/** The proxy as the config names it: `ProxyJump bastion → second`, or
 *  `ProxyCommand`. The words are OpenSSH's, so they are not translated. */
export function sshAliasProxyName(proxy: SshAliasProxy): string {
	return proxy.kind === "jump"
		? `ProxyJump ${proxy.hops.join(" → ")}`
		: "ProxyCommand";
}

type UnfollowableRoute = Exclude<SshAliasRoute, { kind: "follows" }>;

/** Why connections cannot follow `route`, in words for the person. */
function refusalOf(
	alias: string,
	route: UnfollowableRoute,
): { readonly code: string; readonly message: string } {
	switch (route.kind) {
		case "unresolved":
			return {
				code: "ssh_config_route_unavailable",
				message: t("ssh.hostDialog.aliasUnresolved", { alias }),
			};
		case "lost":
			return {
				code: "ssh_config_alias_lost",
				message: t("ssh.hostDialog.aliasLost", { alias }),
			};
		case "refused":
			return {
				code: "ssh_config_route_unsupported",
				message: t("ssh.hostDialog.aliasUnsupported", {
					alias,
					route: route.proxy ? sshAliasProxyName(route.proxy) : "",
				}),
			};
	}
}

/** Where `ssh <alias>` goes now, as `ssh -G` says, and whether connections to
 *  the Host `saved` follow it there.
 *
 *  Throws for an alias that connections could not follow: one OpenSSH cannot
 *  resolve, one routed through a proxy this platform cannot run, or one the
 *  config lost since the Host was saved. What OpenSSH or the backend said goes
 *  to the log; the error says it in words for the person. */
export async function resolveSshConfigAlias(
	alias: string,
	saved?: SshHostPlace & Pick<SshHostConfig, "auth">,
): Promise<SshAliasDestination | undefined> {
	const route = await readSshConfigAliasRoute(alias, saved);
	if (route === undefined || route.kind === "follows") return route?.destination;
	const { code, message } = refusalOf(alias, route);
	console.warn("[ssh config alias]", code, route.detail);
	throw Object.assign(new Error(message), { code });
}

/** What a row of the SSH config list says beside its alias. */
export interface SshAliasRowNote {
	/** Where connections go, where that is not the address the row stands
	 *  for, and the proxy on the way: `ops@10.0.0.9:2200 via ProxyJump
	 *  bastion → second`. */
	readonly detail?: string;
	/** Why this computer cannot follow the route, so the row says so before
	 *  it is clicked. */
	readonly refusal?: string;
}

/** The note for the row of `alias`, which stands for `listed`: its
 *  registered Host, or the address the config file's own block gives. */
export function sshAliasRowNote(
	alias: string,
	route: SshAliasRoute | undefined,
	listed: SshHostAddress,
): SshAliasRowNote {
	const reached =
		route?.kind === "follows" ? route.destination : route?.kind === "refused" ? route : null;
	if (!reached) return {};
	const parts = [
		...(sameSshHostAddress(reached.address, listed)
			? []
			: [sshHostAddressText(reached.address)]),
		...(reached.proxy
			? [t("ssh.aliasRoute.via", { route: sshAliasProxyName(reached.proxy) })]
			: []),
	];
	return {
		...(parts.length > 0 && { detail: parts.join(" ") }),
		...(route?.kind === "refused" && { refusal: refusalOf(alias, route).message }),
	};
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
