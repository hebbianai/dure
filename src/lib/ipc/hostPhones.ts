/**
 * A server's own phone hub (#2247), reached over the server's backend profile:
 * its phones, a code to pair one, taking a code back and removing a phone. The
 * native side is `src-tauri/src/hub/host_commands.rs`.
 */

import { invoke } from "@tauri-apps/api/core";
import { createBroadcast } from "@/lib/state/broadcast";
import {
	type CodeWithdrawal,
	type HubAlertRules,
	onHubRemovals,
	type PairedDevice,
	type PairingOffer,
} from "@/lib/ipc/system";

export type HostPhones =
	/** The server's backend predates servers' own phone hubs. */
	| { state: "needs_update" }
	/** The Dure app on that server pairs its phones itself. */
	| { state: "pairs_in_its_app" }
	/** Nobody turned the hub on yet. Pairing a phone does. */
	| { state: "off" }
	| { state: "on"; devices: PairedDevice[] };

/** The server's phones. Asking turns nothing on. */
export const hubHostPhones = (profileId: string) =>
	invoke<HostPhones>("hub_host_phones", { profileId });

const changed = createBroadcast<string>();

/** Cards share a read of their own server. A change in Settings supersedes
 * even a read that is still in flight. */
export function serverPhoneCheck(profileId: string) {
	const listeners = new Set<(allowed: boolean) => void>();
	let reading: Promise<HostPhones> | undefined;
	let stop: (() => void) | undefined;
	const read = async () => {
		const request = hubHostPhones(profileId);
		reading = request;
		const phones = await request.catch(() => undefined);
		if (request !== reading) return;
		reading = undefined;
		const allowed = phones?.state === "on" && phones.devices.some((phone) =>
			phone.answers_allowed === true && (phone.connected ?? phone.redeemed?.connected) === true,
		);
		for (const tell of listeners) tell(allowed);
	};
	return (tell: (allowed: boolean) => void) => {
		listeners.add(tell);
		if (!stop) {
			const unsubscribe = changed.subscribe((id) => {
				if (id === profileId) void read();
			});
			// Removing a phone here can also remove it on each of its servers.
			const removals = onHubRemovals(() => {
				if (listeners.size) void read();
			}).catch(() => undefined);
			stop = () => {
				unsubscribe();
				void removals.then((unlisten) => unlisten?.());
			};
		}
		if (!reading) void read();
		return () => {
			listeners.delete(tell);
			if (!listeners.size) {
				stop?.();
				stop = undefined;
				reading = undefined;
			}
		};
	};
}

/** Draw a one-time code a phone pairs with the server by. `hostLabel` is the
 * person's name for the server, which the phone shows. The default relay is
 * asked for; a server that has phones keeps theirs. */
export const hubHostPairingOffer = (
	profileId: string,
	deviceLabel: string,
	hostLabel: string,
	choices: HubAlertRules,
) =>
	invoke<PairingOffer>("hub_host_pairing_offer", {
		profileId,
		deviceLabel,
		hostLabel,
		relayEndpoint: "",
		choices,
	});

/** Take back a code drawn on the server, unless a phone has used it. */
export const hubHostCodeWithdraw = (profileId: string, deviceId: string) =>
	invoke<CodeWithdrawal>("hub_host_code_withdraw", {
		profileId,
		deviceId,
	});

/** Whether a phone paired with the server may answer for the person there. Only
 * the main window may say it, and there only its card does. A server that goes by
 * the Dure app on another computer refuses, unless `replace`. */
export const hubHostPhoneAnswers = (
	profileId: string,
	deviceId: string,
	allow: boolean,
	replace: boolean,
) => invoke<void>("hub_host_phone_answers", { profileId, deviceId, allow, replace })
	.finally(() => changed.publish(profileId));

/** Remove a phone from the server's hub. `false` when it was not paired. */
export const hubHostPhoneRemove = (profileId: string, deviceId: string) =>
	invoke<boolean>("hub_host_phone_remove", { profileId, deviceId })
		.finally(() => changed.publish(profileId));
