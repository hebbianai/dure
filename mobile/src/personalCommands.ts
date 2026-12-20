/**
 * What agents say to the person, on the computer that runs them (#2824): the
 * list, a conversation, an answer and what was read. Asked only where the
 * computer's listing says `personal`. The documents are the desktop's own and
 * read by the same code (`@/lib/team/client`).
 */

import type { TeamQuery, TeamRefused } from "@/lib/team/client/contract";
import type { HostDocument } from "@/lib/team/client/wireReaders";
import { readHostDocument } from "@/lib/team/client/hostDocument";
import { OWN_BOX } from "./hostListing";
import { invoke } from "./invokeCommand";

/** What `hub_open` carries of it. Absent from an older computer. */
export interface PersonalWire {
	personal?: boolean;
}

/** Why a computer gave no document (`PersonalFailure`). With `unavailable` it
 *  isn't known whether a command was done; sending it again is safe. */
type PersonalFailure = "invalid_request" | "agent_unknown" | "remote_unsupported" | "unavailable" | "unknown";

/** `hub_personal_query`'s and `hub_personal_command`'s answer. */
export type PersonalOutcome = { readonly result: unknown } | { readonly failed: PersonalFailure };

/** What a phone may do (`PersonalCommand`). */
export type PersonalCommand =
	| { readonly do: "open"; readonly agentId: string }
	| {
			readonly do: "post";
			readonly conversation: string;
			readonly body: string;
			/** Names this answer: sent again with the same one, it posts once. */
			readonly clientId: string;
			readonly readThrough?: number;
	  }
	| { readonly do: "mark_read"; readonly conversation: string; readonly seq: number };

/** What a phone may ask (`PersonalQuery`). */
export type PersonalQuery = Extract<TeamQuery, { read: "recent" | "timeline" }>;

export const personalCommands = {
	hubPersonalQuery: (hubId: string, query: PersonalQuery) =>
		invoke<PersonalOutcome>("hub_personal_query", { id: hubId, input: { boxId: OWN_BOX, query } }),

	hubPersonalCommand: (hubId: string, command: PersonalCommand) =>
		invoke<PersonalOutcome>("hub_personal_command", { id: hubId, input: { boxId: OWN_BOX, command } }),
};

/** What `read` makes of the computer's document, or why there is none. */
export function readPersonal<T>(
	outcome: PersonalOutcome,
	read: (document: HostDocument) => T | TeamRefused,
): T | TeamRefused {
	if ("failed" in outcome) return { refused: { reason: `computer.${outcome.failed}` } };
	return readHostDocument(outcome.result, read);
}
