/**
 * The server keys that wait on the person, as a paired computer sends them
 * (#1787): the catalog's asks, which `hub_open` carries beside the sessions,
 * and the one command that answers one.
 */

import { invoke } from "./invokeCommand";

/**
 * A server key that waits on the person, as the computer built it from its
 * own files. Only the label and the Agent are words the computer's screen
 * added, and the computer left out any a phone can't show as written.
 */
export interface HubKeyAsk {
	host_id: string;
	host_label: string | null;
	/** The known_hosts name the key would be filed under: the address Dure
	 * dials, or the Host's alias for its key. */
	name: string;
	key_type: string;
	fingerprint: string;
	/** With the three above, names the ask an answer is for. */
	since: string;
	asked_by: string | null;
	/** Whether this phone may accept it. The computer checks again. */
	plain: boolean;
}

/** What `hub_open` carries of them. Absent from an older computer. */
export interface KeyAskWire {
	ssh_key_asks?: HubKeyAsk[];
	/** The computer takes an answer to them. */
	ssh_key_answer?: boolean;
}

/** What became of an answer to a server key. */
export type HubKeyAnswerOutcome =
	| "accepted"
	| "already_trusted"
	| "declined"
	| "stale"
	| "check_on_computer"
	| "not_unknown"
	| "refused"
	| "unknown";

export interface HubKeyAnswerResult {
	hub_ssh_key_answer_version: number;
	outcome: HubKeyAnswerOutcome;
	advice?: string;
	/** With `check_on_computer`: the person has not allowed this phone to answer
	 * for them. Once they do, it may answer the same ask. */
	phone_not_allowed?: boolean;
}

export const keyAskCommands = {
	/**
	 * Accept or decline a server key that waits on the person, on the
	 * computer that listed it. The screen checks the owner before an accept.
	 */
	hubSshKeyAnswer: (
		hubId: string,
		ask: Pick<HubKeyAsk, "host_id" | "name" | "fingerprint" | "since">,
		accept: boolean,
	) =>
		invoke<HubKeyAnswerResult>("hub_ssh_key_answer", {
			id: hubId,
			input: {
				hostId: ask.host_id,
				name: ask.name,
				fingerprint: ask.fingerprint,
				since: ask.since,
				accept,
			},
		}),
};
