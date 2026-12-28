/**
 * What agents say to the person, on the computer that runs them (#2824): the
 * list, a conversation, an answer and what was read. Asked only where the
 * computer's listing says `personal`. The documents are the desktop's own and
 * read by the same code (`@/lib/team/client`).
 */

import type { TeamQuery, TeamRefused } from "@/lib/team/client/contract";
import { type RecentListRow, recentAgent } from "@/lib/team/recentConversations";
import type { TeamAnswerGiven, TeamParty } from "@/lib/team/teamModel";
import { type Document, record } from "@/lib/team/client/wireReaders";
import { readHostDocument } from "@/lib/team/client/hostDocument";
import { invoke } from "./invokeCommand";
import { placeOf } from "./personalPlaces";

/** Work can open a direct conversation even when it is absent from recent. */
export interface PersonalTalk {
	/** The message selected in Work, only for this opening. */
	readonly match?: number;
	readonly key: string;
	readonly source: Pick<RecentListRow["source"], "id" | "label">;
	readonly row: RecentListRow["row"] | {
		conversation: string;
		kind: "dm";
		with: [TeamParty];
		lastReadSeq?: never;
	};
}

/** Why a conversation did not open. `gone`: the computer no longer has the
 * agent, so another try can't help. */
export interface OpenProblem {
	readonly text: string;
	readonly gone: boolean;
}

export function talkAgent(row: PersonalTalk["row"]): TeamParty | undefined {
	return "newest" in row ? recentAgent(row) : row.with[0];
}

/** What `hub_open` carries of it. Absent from an older computer. */
export interface PersonalWire {
	personal?: boolean;
	/** It takes what the person chose or filled in for an agent's question. */
	personal_answers?: boolean;
	personal_search_v1?: boolean;
	secret_v1?: boolean;
	secret_until_v1?: boolean;
	/** It says which message is a newer version of which, to a question that names that. */
	messages_replace_v1?: boolean;
}

/** Why a computer gave no document (`PersonalFailure`). With `unavailable` it
 *  isn't known whether a command was done; sending it again is safe. */
type PersonalFailure =
	| "invalid_request"
	| "agent_unknown"
	| "remote_unsupported"
	| "unavailable"
	/** The upload named is none that is coming in: it waited too long. */
	| "upload_lost"
	/** The person has not allowed this phone to answer for them yet. */
	| "phone_not_allowed"
	| "unknown";

/** The reasons (`readPersonal`) that leave open whether a command was done. */
export const UNSURE: ReadonlySet<string | undefined> = new Set(["computer.unavailable", "computer.unknown"]);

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
			/** The files it carries, by the ids their uploads gave. */
			readonly attachments?: readonly string[];
			/** The message it answers or refers to; `value` is set for a question card,
			 * omitted for a targeted reply in words (#4837). */
			readonly answers?: { readonly seq: number; readonly value?: TeamAnswerGiven };
	  }
	| { readonly do: "mark_read"; readonly conversation: string; readonly seq: number }
	| {
			readonly do: "upload_begin";
			readonly conversation: string;
			readonly name: string;
			readonly clientId: string;
			readonly bytes: number;
			readonly sha256: string;
	  }
	| { readonly do: "upload_part"; readonly upload: string; readonly offset: number; readonly data: string }
	| { readonly do: "upload_end" | "upload_cancel"; readonly upload: string };

/** What a phone may ask (`PersonalQuery`). */
export type PersonalQuery =
	| Extract<TeamQuery, { read: "recent" }>
	| (Extract<TeamQuery, { read: "search" }> & { readonly kinds: readonly ["dm"] })
	| (Extract<TeamQuery, { read: "timeline" }> & {
			/** What the phone reads of a message beyond what every computer sends (`messageFeatures.ts`). */
			readonly reads?: readonly string[];
	  })
	| {
			readonly read: "file";
			readonly conversation: string;
			/** The message that carries it. */
			readonly seq: number;
			readonly attachment: string;
			readonly offset: number;
			readonly limit: number;
	  };

/** A file that came with a message, whole. */
export interface ReceivedFile {
	readonly name: string;
	/** What its bytes are, as the computer found them. */
	readonly mediaType: string;
	readonly dataB64: string;
}

/** Each command names a place (`personalPlaces.ts`): a computer, or a server it
 *  asks for this phone. */
export const personalCommands = {
	hubPersonalQuery: (place: string, query: PersonalQuery) => {
		const { hubId, boxId } = placeOf(place);
		return invoke<PersonalOutcome>("hub_personal_query", { id: hubId, input: { boxId, query } });
	},

	hubPersonalCommand: (place: string, command: PersonalCommand) => {
		const { hubId, boxId } = placeOf(place);
		return invoke<PersonalOutcome>("hub_personal_command", { id: hubId, input: { boxId, command } });
	},

	/** Shows it in the phone's own viewer. Rejects with `no_app` where nothing
	 * on the phone opens its kind. */
	showReceivedFile: (file: ReceivedFile) => invoke<void>("show_received_file", { file }),
};

/** What `read` makes of the computer's document, or why there is none. */
export function readPersonal<T>(
	outcome: PersonalOutcome,
	read: (document: Document) => T | TeamRefused,
): T | TeamRefused {
	if ("failed" in outcome) return { refused: { reason: `computer.${outcome.failed}` } };
	// The linked server's capability refusal comes from the desktop bridge,
	// before the workspace can return a core refusal.
	const refusal = record(outcome.result)?.refused;
	if (record(refusal)?.reason === "unsupported") return { refused: { reason: "unsupported" } };
	return readHostDocument(outcome.result, read);
}
