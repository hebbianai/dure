// ipc/sshProfilePin — the app writes a backend profile's pinned host keys,
// from the keys it trusts for the profile's Host, under its own trust lock
// (#2232). `dure profiles add` and `dure backend install` ask for it through
// `/ssh/hosts/pin`; the app never writes a key, a name or a path the request
// carries.
import { invoke } from "@tauri-apps/api/core";
import type { SshHostKeyQuestion } from "@/lib/ipc/sessions";

/** What the CLI verified the backend with: the known_hosts name it filed the
 *  keys under and their fingerprints, in order. */
export interface SshProfilePinRequest {
	profileId: string;
	name: string;
	fingerprints: string[];
}

/** The copy holds `keys` now; `changed` where it didn't before. A refusal
 *  leaves the copy as it was. */
export type SshProfilePinAnswer =
	| {
			state: "pinned";
			changed: boolean;
			keys: { keyType: string; fingerprint: string }[];
	  }
	| { state: "refused"; code: string; message: string };

export const sshProfilePin = (
	question: SshHostKeyQuestion & { hostId: string },
	request: SshProfilePinRequest,
) => invoke<SshProfilePinAnswer>("ssh_profile_pin", { question, request });
