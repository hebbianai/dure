/**
 * Settings → Mobile → Servers (#2247): the servers with a Dure backend, whose
 * own phone hub a phone can pair with to reach it while this computer is off.
 * The rules of what each row says are here; the components only draw them.
 */

import { t } from "@/lib/i18n";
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
 * With this set, the page must list each server's phones and be able to remove
 * one there: a phone stays allowed to answer when another app takes over the
 * server's answers (#3460). Stopping only its answers would be better still.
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
		if (read.kind === "read" && !listed) return [];
		const holds = listed || heldAs !== undefined;
		return [{ profileId, name, holds, ...(heldAs !== undefined && { heldAs }) }];
	});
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

/** The server takes answers about its phones from the Dure app on another
 *  computer (`phone_hub/signed_answers.rs`, `signed_folder_trust.rs`). */
export const goesByOtherApp = (cause: unknown): boolean =>
	refusal(cause).code === "phone_answers_other_app" ||
	refusal(cause).code === "folder_trust_other_app";

const UNPINNED: ReadonlySet<string | undefined> = new Set([
	"backend_scope_mismatch",
	"server_id_shared",
]);

/** This app signs no answer for the server, whose ID it hasn't confirmed. */
export const unpinnedServer = (cause: unknown): boolean => UNPINNED.has(refusal(cause).code);

/** What the person reads then about `server`: its row in Settings says why. */
export const unpinnedServerLine = (cause: unknown, server: string): string | undefined =>
	unpinnedServer(cause)
		? t("settings.mobile.answers.serverId", { server, page: t("settings.nav.servers") })
		: undefined;

/** What the person reads when their answer about a phone didn't get through;
 *  `server` names the server the phone is paired with, if it is one's. */
export function answerRefusal(cause: unknown, server?: string): string {
	if (server !== undefined) {
		if (goesByOtherApp(cause)) return t("settings.mobile.answers.otherApp", { server });
		if (refusal(cause).code === "phone_answers_clock_behind")
			return t("settings.mobile.answers.clockBehind", { server });
		const unpinned = unpinnedServerLine(cause, server);
		if (unpinned) return unpinned;
	}
	return t("settings.mobile.answers.failed", { error: refusalDetails(cause) });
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
