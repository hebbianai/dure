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
	const { host, port, user, knownHostsName, routeDigest, routeChange } = report;
	const { accepted, lost, proxy, refusal } = report;
	if (lost) return { kind: "lost", detail: lost };
	if (refusal) {
		return { kind: "refused", address: { host, port, user }, proxy, detail: refusal };
	}
	const address = {
		host,
		port,
		user,
		knownHostsName,
		...(routeDigest ? { routeDigest } : {}),
	};
	return {
		kind: "follows",
		destination: { address, ...(routeChange ? { routeChange } : {}), accepted, proxy },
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

/** The proxy's words as the config names it: `ProxyJump`, then each hop, the
 *  arrow before each later one; or `ProxyCommand`. The words are OpenSSH's,
 *  so they are not translated. A line that wraps them keeps each one whole. */
function proxyWords(proxy: SshAliasProxy): string[] {
	if (proxy.kind === "command") return ["ProxyCommand"];
	return ["ProxyJump", ...proxy.hops.map((hop, at) => (at === 0 ? hop : `→ ${hop}`))];
}

/** The proxy as the config names it: `ProxyJump bastion → second`, or
 *  `ProxyCommand`. */
export function sshAliasProxyName(proxy: SshAliasProxy): string {
	return proxyWords(proxy).join(" ");
}

/** Where `{route}` stands in a message: what `t()` puts there to be found. */
const ROUTE_SLOT = "\u0000";

/** "via {route}" in this window's language, as words: the message's own
 *  words around the proxy's. */
function viaWords(proxy: SshAliasProxy): string[] {
	const [before = "", after = ""] = t("ssh.aliasRoute.via", { route: ROUTE_SLOT }).split(
		ROUTE_SLOT,
	);
	const words = (text: string) => text.split(/\s+/).filter(Boolean);
	return [...words(before), ...proxyWords(proxy), ...words(after)];
}

/** Where `route` leads and through what, for a route connections follow and
 *  for one this platform refuses; null where OpenSSH said nothing usable. */
export function sshAliasReach(
	route: SshAliasRoute | undefined,
): { readonly address: SshHostAddress; readonly proxy: SshAliasProxy | null } | null {
	if (route?.kind === "follows") return route.destination;
	if (route?.kind === "refused") return route;
	return null;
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

/** The error for `alias`, which connections cannot follow: why, in words for
 *  the person, with its code. What OpenSSH or the backend said goes to the
 *  log. */
export function unfollowableAlias(
	alias: string,
	route: UnfollowableRoute,
): Error & { readonly code: string } {
	const { code, message } = refusalOf(alias, route);
	console.warn("[ssh config alias]", code, route.detail);
	return Object.assign(new Error(message), { code });
}

/** Where `ssh <alias>` goes now, as `ssh -G` says, and whether connections to
 *  the Host `saved` follow it there.
 *
 *  Throws for an alias that connections could not follow: one OpenSSH cannot
 *  resolve, one routed through a proxy this platform cannot run, or one the
 *  config lost since the Host was saved ({@link unfollowableAlias}). */
export async function resolveSshConfigAlias(
	alias: string,
	saved?: SshHostPlace & Pick<SshHostConfig, "auth">,
): Promise<SshAliasDestination | undefined> {
	const route = await readSshConfigAliasRoute(alias, saved);
	if (route === undefined || route.kind === "follows") return route?.destination;
	throw unfollowableAlias(alias, route);
}

/** What a row of the SSH config list says beside its alias. */
export interface SshAliasRowNote {
	/** Where connections go, where that is not the address the row stands
	 *  for, and the proxy on the way, as the words of `ops@10.0.0.9:2200 via
	 *  ProxyJump bastion → second`. A line that wraps them breaks only between
	 *  words: never inside a host name, and before an arrow, not after it. */
	readonly detail?: readonly string[];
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
	const reached = sshAliasReach(route);
	if (!reached) return {};
	const words = [
		...(sameSshHostAddress(reached.address, listed)
			? []
			: [sshHostAddressText(reached.address)]),
		...(reached.proxy ? viaWords(reached.proxy) : []),
	];
	return {
		...(words.length > 0 && { detail: words }),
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
