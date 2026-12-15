import {
	BACKEND_FEATURES,
	type SshAcceptedKey,
	type SshKeyAsk,
	sshHostKeyAsks,
} from "@/lib/ipc";
import { useSshKeyTrustList } from "@/lib/ssh/dureAcceptedKeys";

const NONE: readonly SshKeyAsk[] = [];
const asListed = (asks: readonly SshKeyAsk[]) => asks;

/** The keys waiting for the person and the ones they declined, read when the
 *  caller mounts and again each time they change, while `reading`. An app
 *  that asks about no keys lists none. */
export function useSshKeyAsks(reading = true): readonly SshKeyAsk[] {
	return useSshKeyTrustList(
		BACKEND_FEATURES.sshHostKeyAsks,
		sshHostKeyAsks,
		asListed,
		NONE,
		reading,
	);
}

/** Each Host's ask, as its row shows it: one waiting before one declined,
 *  the newest first. */
export function keyAsksByHost(
	asks: readonly SshKeyAsk[],
): ReadonlyMap<string, SshKeyAsk> {
	const byHost = new Map<string, SshKeyAsk>();
	for (const ask of asks) {
		const shown = byHost.get(ask.hostId);
		if (!shown || outranks(ask, shown)) byHost.set(ask.hostId, ask);
	}
	return byHost;
}

function outranks(ask: SshKeyAsk, other: SshKeyAsk): boolean {
	if (ask.state !== other.state) return ask.state === "waiting";
	return ask.since > other.since;
}

/** The state a Host's one key mark shows. */
export type SshHostKeyState =
	| { kind: "accepted"; keys: readonly SshAcceptedKey[] }
	| { kind: "waiting"; ask: SshKeyAsk }
	| { kind: "declined"; ask: SshKeyAsk };

/** What a Host's key mark shows: a key waiting for the person first, then a
 *  key accepted in Dure, then a declined one; none where there is nothing. */
export function hostKeyMarkState(
	accepted: readonly SshAcceptedKey[] | undefined,
	ask: SshKeyAsk | undefined,
): SshHostKeyState | undefined {
	if (ask?.state === "waiting") return { kind: "waiting", ask };
	if (accepted && accepted.length > 0) return { kind: "accepted", keys: accepted };
	if (ask?.state === "declined") return { kind: "declined", ask };
	return undefined;
}

/** The keys waiting for the person, oldest first, of the Hosts `hostIds`
 *  names: a card stands only for a Host the app lists. */
export function waitingKeyAsks(
	asks: readonly SshKeyAsk[],
	hostIds: ReadonlySet<string>,
): SshKeyAsk[] {
	return asks
		.filter((ask) => ask.state === "waiting" && hostIds.has(ask.hostId))
		.sort((a, b) => (a.since < b.since ? -1 : a.since > b.since ? 1 : 0));
}

/** `waiting` with the card `front` first, where it still waits: the card the
 *  person brought to the front. */
export function withCardInFront(
	waiting: readonly SshKeyAsk[],
	front: { hostId: string; fingerprint: string } | undefined,
): readonly SshKeyAsk[] {
	const index = !front
		? -1
		: waiting.findIndex(
				(ask) => ask.hostId === front.hostId && ask.fingerprint === front.fingerprint,
			);
	return index <= 0
		? waiting
		: [waiting[index], ...waiting.slice(0, index), ...waiting.slice(index + 1)];
}

/** The Hosts whose key is filed under `name`, the known_hosts name a refused
 *  connection names: by the name saved with an alias's Host, which takes the
 *  address's place as `HostKeyAlias` does, or else by the address. */
export function hostsFiledUnder<Host extends { host: string; port: number; knownHostsName?: string }>(
	hosts: readonly Host[],
	name: string,
): Host[] {
	const wanted = name.toLowerCase();
	return hosts.filter(
		(host) =>
			(
				host.knownHostsName ??
				(host.port === 22 ? host.host : `[${host.host}]:${host.port}`)
			).toLowerCase() === wanted,
	);
}

/** Whether accepting the key is more than one press: the server showed
 *  another key before, a fingerprint given didn't match it, it replaces a
 *  key trusted before, or Dure refused a key for the name as changed. */
export function keyAskWarns(ask: SshKeyAsk): boolean {
	return (
		ask.earlier.length > 0 ||
		ask.replaces.length > 0 ||
		ask.changedBefore.length > 0
	);
}

/** The address Dure dials for a Host, as `user@host:port`, with the port
 *  only where it is not 22. */
export function dialledAddress(host: {
	user: string;
	host: string;
	port: number;
}): string {
	const at = host.host.includes(":") ? `[${host.host}]` : host.host;
	return `${host.user}@${at}${host.port === 22 ? "" : `:${host.port}`}`;
}

/** Whether `name`, the known_hosts name a key is filed under, says more than
 *  the address does: an alias's own key name, say. */
export function filedElsewhere(
	name: string,
	host: { host: string; port: number },
): boolean {
	const plain = host.port === 22 ? host.host : `[${host.host}]:${host.port}`;
	return name.toLowerCase() !== plain.toLowerCase();
}
