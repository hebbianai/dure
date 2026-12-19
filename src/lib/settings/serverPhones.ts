/**
 * Settings → Mobile → Servers (#2247): the servers with a Dure backend, whose
 * own phone hub a phone can pair with to reach it while this computer is off.
 * The rules of what each row says are here; the components only draw them.
 */

import {
	type DureBackendProfileSummary,
	hostNamedByBackend,
} from "@/lib/ipc/dureBackendProfiles";
import type { HostPhones } from "@/lib/ipc/hostPhones";
import type { AskedServer, PairedDevice } from "@/lib/ipc/system";
import type { SshHostConfig } from "@/types";

/**
 * The first phone app release that is right with a server. Until it is out the
 * page lists no servers. It must be later than 0.1.13, which can pair but shows
 * a server's agents twice and alerts twice (#2495, #2533, #2537).
 * Two more things come before this is set (#2247): a server's agents show
 * their state on a phone (#1246 S4), and the relay says how many hubs it has.
 */
export const SERVER_PHONES_SINCE: string | undefined = undefined;

/** A server as the list names it: after the Host its backend is of. */
export interface PhoneServer {
	readonly profileId: string;
	readonly name: string;
	/** The SSH Host it is named after. A phone names the server by it too. */
	readonly hostId?: string;
}

/** The servers with a backend, by name. */
export function phoneServers(
	profiles: readonly DureBackendProfileSummary[],
	hosts: readonly SshHostConfig[],
): PhoneServer[] {
	return profiles
		.filter(({ kind }) => kind === "ssh")
		.map((profile) => {
			const host = hostNamedByBackend(profile, profiles, hosts);
			return {
				profileId: profile.id,
				name: host?.name ?? profile.id,
				...(host && { hostId: host.id }),
			};
		})
		.sort((left, right) => left.name.localeCompare(right.name));
}

/** What is known of one server's phones. */
export type ServerPhonesRead =
	| { readonly kind: "reading"; readonly known: readonly PairedDevice[] }
	| { readonly kind: "read"; readonly phones: HostPhones }
	| {
			readonly kind: "failed";
			readonly cause: unknown;
			/** The phones it had when it was last read: they may still reach it,
			 *  since they don't go through this computer. */
			readonly known: readonly PairedDevice[];
	  };

/** The phones a read shows: the list, or the last one known. */
export function phonesOf(read: ServerPhonesRead): readonly PairedDevice[] {
	if (read.kind !== "read") return read.known;
	return read.phones.state === "on" ? read.phones.devices : [];
}

/** The servers to ask when the person removes `phone` from this computer: each
 * but those whose own list, as read now, has no trace of it. The list says who
 * a phone is at this computer (`known_as`), and the phone may say which one it
 * is there (`held_hosts`). Neither has to be right: the server's answer is. */
export function serversToAsk(
	phone: PairedDevice,
	rows: readonly { readonly server: PhoneServer; readonly read: ServerPhonesRead }[],
): AskedServer[] {
	return rows.flatMap(({ server: { profileId, name, hostId }, read }) => {
		const heldAs = phone.held_hosts?.find(({ box_id }) => box_id === hostId)?.device_id;
		const listed = phonesOf(read).some(
			({ device_id, known_as }) =>
				known_as?.device_id === phone.device_id || device_id === heldAs,
		);
		// A backend from before this says nothing of its phones here, and still
		// removes one it is asked for.
		const isWhole = read.kind === "read" && read.phones.state !== "needs_update";
		if (isWhole && !listed) return [];
		const holds = listed || heldAs !== undefined;
		return [{ profileId, name, holds, ...(heldAs !== undefined && { heldAs }) }];
	});
}

/** This computer, and the phones paired with it. */
export interface ThisComputer {
	/** Its hub's certificate, as a server keeps who drew a code. */
	readonly certificate: string;
	readonly phones: readonly PairedDevice[];
}

/**
 * Which phone of this computer a phone on a server is. It's confirmed once both
 * say the same: on the server it named this phone, and this phone, paired here
 * itself, says it's that one there. Its word on the server alone counts for
 * nothing, as a changed app can say anything.
 */
export type PhoneMatch =
	| "confirmed"
	/** Another computer drew its code, by the server's record. */
	| "elsewhere"
	/** This computer drew its code, and no phone here is the one it names. */
	| "notPairedHere"
	/** The app is from before phones said which servers they hold. */
	| "olderApp"
	/** The phone it names says since then that it's another one there, or none. */
	| { readonly deniedBy: string }
	/** The phone hasn't said yet. */
	| "waiting"
	/** Phones name a server after its SSH Host, and this one stands for none. */
	| "cantTell";

export function phoneMatch(
	there: PairedDevice,
	{ hostId }: PhoneServer,
	{ certificate, phones }: ThisComputer,
): PhoneMatch {
	const { known_as: named, drawn } = there;
	if (drawn && drawn.by !== certificate) return "elsewhere";
	const phone =
		named?.computer === certificate
			? phones.find(({ device_id }) => device_id === named.device_id)
			: undefined;
	if (!phone) return "notPairedHere";
	if (hostId === undefined) return "cantTell";
	const { held_hosts = [], held_before = [], not_held = [], said_at_ms } = phone;
	const isThere = [...held_hosts, ...held_before].some(
		({ box_id, device_id }) => box_id === hostId && device_id === there.device_id,
	);
	if (isThere) return "confirmed";
	// Before its code was over it may not have been paired there yet.
	const saidSince = drawn && said_at_ms !== undefined && said_at_ms > drawn.over_ms;
	const saysOther = held_hosts.some(({ box_id }) => box_id === hostId) || not_held.includes(hostId);
	if (saidSince && saysOther) return { deniedBy: phone.label };
	return phone.tells_held_hosts === false ? "olderApp" : "waiting";
}

/** Whether some phone in `rows` may yet confirm which one it is, by itself. */
export const anyMayConfirm = (
	rows: readonly { readonly server: PhoneServer; readonly read: ServerPhonesRead }[],
	here: ThisComputer,
): boolean =>
	rows.some(({ server, read }) =>
		phonesOf(read).some((device) => {
			const match = phoneMatch(device, server, here);
			return match === "waiting" || match === "olderApp" || typeof match === "object";
		}),
	);

/** What a phone's row on a server says of it, besides its name. */
export interface PhoneMatchCopy {
	readonly id: string;
	readonly values?: { readonly phone: string };
	/** It may mean trouble, where the rest only says how things are. */
	readonly attention?: true;
}

export function phoneMatchCopy(match: PhoneMatch): PhoneMatchCopy | undefined {
	if (match === "confirmed") return undefined;
	if (typeof match === "object")
		return {
			id: "settings.mobile.servers.match.denied",
			values: { phone: match.deniedBy },
			attention: true,
		};
	return { id: `settings.mobile.servers.match.${match}` };
}

/** A server with phones that could be one the person removed here. */
export interface UnmatchedOn {
	readonly server: PhoneServer;
	readonly phones: readonly PairedDevice[];
}

/** The phones this computer's codes brought to its servers that aren't confirmed,
 * whatever the reason: each could be one the person removed. Those that go with
 * a phone that is still being removed (`goingToo`) are not among them, nor a phone of another
 * computer: the removal itself says where one of these may stay. */
export function unmatchedPhones(
	goingToo: ReadonlySet<string>,
	rows: readonly { readonly server: PhoneServer; readonly read: ServerPhonesRead }[],
	here: ThisComputer,
): UnmatchedOn[] {
	return rows
		.map(({ server, read }) => ({
			server,
			phones: phonesOf(read).filter((device) => {
				const match = phoneMatch(device, server, here);
				const named = device.known_as;
				const names = named?.computer === here.certificate && here.phones.every(
					({ device_id }) => device_id !== named.device_id,
				);
				// While the server is asked again, the list is from before.
				const goesToo = names && (goingToo.has(named.device_id) || read.kind === "reading");
				return match !== "confirmed" && match !== "elsewhere" && !goesToo;
			}),
		}))
		.filter(({ phones }) => phones.length > 0);
}

/** A phone the person removed whose removal the server did not confirm. */
export interface UnconfirmedRemoval {
	readonly device: PairedDevice;
	readonly cause: unknown;
}

/** What a row can offer besides the phones it lists. */
type ServerOffer = "pair" | "retry" | "showInBackends";

/** What a server's row says, as a translation ID, and offers. */
export interface ServerRowCopy {
	readonly id?: string;
	/** It failed, where the rest only says how things are. */
	readonly failed?: true;
	readonly offer?: ServerOffer;
}

/** Why the native side refused, as it answers (`HostHubFailure`). */
function refusal(cause: unknown): { code?: string; message: string } {
	if (typeof cause === "object" && cause !== null && "message" in cause) {
		const { code, message } = cause as { code?: unknown; message: unknown };
		return {
			...(typeof code === "string" && { code }),
			message: String(message),
		};
	}
	return { message: String(cause) };
}

/** What a refusal says in the failure details. */
export const refusalDetails = (cause: unknown): string => {
	const { code, message } = refusal(cause);
	return code === undefined ? message : `${message} (${code})`;
};

/** The codes of a connection that did not get an answer. */
const NO_ANSWER: ReadonlySet<string | undefined> = new Set([
	"backend_transport_ssh_failed",
	"backend_transport_ssh_unavailable",
	"backend_transport_timeout",
	"backend_transport_unavailable",
	"backend_transport_eof",
]);

/** Settings → Backends words this state, and says what to do, so it says it
 *  here too. */
const NO_HOST_KEY = {
	id: "settings.backends.next.notPinned",
	offer: "showInBackends",
} as const satisfies ServerRowCopy;

/** What a server's row says of its phones, besides listing them. `gone`: Settings
 *  → Backends says that Dure isn't installed there any more. */
export function serverRowCopy(read: ServerPhonesRead, gone = false): ServerRowCopy {
	if (read.kind === "reading") return { id: "settings.mobile.servers.reading" };
	if (read.kind === "failed") {
		const { code } = refusal(read.cause);
		// The one code of a server whose login finds no Dure.
		if (gone && code === "backend_transport_ssh_failed")
			return {
				id: "settings.backends.host.gone",
				failed: true,
				offer: "showInBackends",
			};
		if (NO_ANSWER.has(code))
			return {
				id: "settings.mobile.servers.unreachable",
				failed: true,
				offer: "retry",
			};
		if (code === "backend_transport_host_key_not_pinned")
			return { ...NO_HOST_KEY, failed: true };
		if (code === "phone_hub_home_unknown")
			return { id: "settings.mobile.servers.appTooOld", failed: true };
		return {
			id: "settings.mobile.servers.readFailed",
			failed: true,
			offer: "retry",
		};
	}
	switch (read.phones.state) {
		case "needs_update":
			return {
				id: "settings.mobile.servers.needsUpdate",
				offer: "showInBackends",
			};
		case "pairs_in_its_app":
			return { id: "settings.mobile.servers.pairsInItsApp" };
		case "off":
			return { id: "settings.mobile.servers.noPhones", offer: "pair" };
		case "on":
			return read.phones.devices.length === 0
				? { id: "settings.mobile.servers.noPhones", offer: "pair" }
				: { offer: "pair" };
	}
}

const PAIRING_REFUSALS: ReadonlyMap<string | undefined, string> = new Map([
	["phone_hub_unsupported", "settings.mobile.servers.needsUpdate"],
	["phone_hub_home_used_by_app", "settings.mobile.servers.pairsInItsApp"],
	["host_hub_relay_unreachable", "settings.mobile.servers.pair.noRelay"],
	["backend_transport_host_key_not_pinned", NO_HOST_KEY.id],
	["host_hub_computer_not_ready", "settings.mobile.servers.pair.computerNotReady"],
]);

/** The sentence, as a translation ID, for why no code is shown. */
export function pairingRefusalLine(cause: unknown): string {
	return (
		PAIRING_REFUSALS.get(refusal(cause).code) ??
		"settings.mobile.servers.pair.failed"
	);
}
