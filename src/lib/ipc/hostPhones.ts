/**
 * A server's own phone hub (#2247), reached over the server's backend profile:
 * its phones, a code to pair one, taking a code back and removing a phone. The
 * native side is `src-tauri/src/hub/host_commands.rs`.
 */

import { invoke } from "@tauri-apps/api/core";
import type {
	CodeWithdrawal,
	HubAlertRules,
	PairedDevice,
	PairingOffer,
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

/** Open cards on the same server share a read, never a past permission. */
export function serverPhoneCheck(profileId: string) {
	let reading: Promise<boolean> | undefined;
	return () => reading ??= hubHostPhones(profileId)
		.then((phones) => phones.state === "on" && phones.devices.some(
			(phone) => phone.connected === true && phone.answers_allowed === true,
		))
		.catch(() => false)
		.finally(() => { reading = undefined; });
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
) => invoke<void>("hub_host_phone_answers", { profileId, deviceId, allow, replace });

/** Remove a phone from the server's hub. `false` when it was not paired. */
export const hubHostPhoneRemove = (profileId: string, deviceId: string) =>
	invoke<boolean>("hub_host_phone_remove", { profileId, deviceId });
