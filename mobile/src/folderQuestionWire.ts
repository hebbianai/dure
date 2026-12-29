/**
 * The starts that wait for the person to trust their folder, as a paired
 * computer sends them (#3460): the catalog's questions, which `hub_open`
 * carries beside the sessions, and the one command that answers one.
 */

import { invoke } from "./invokeCommand";

/** One start that waits. The computer left out a name a phone can't show as
 * written, and doesn't send a question whose folder or Agent it can't. */
export interface HubFolderQuestion {
	/** Names the question. */
	operation_id: string;
	/** The whole path. */
	folder: string;
	provider_id: string;
	provider_name?: string;
	/** The account's folder on the computer. None: the person's own login. */
	account?: string;
	account_name?: string;
	/** The Agent that would start there. */
	agent_name: string;
	/** The Agent that asked for it. None: the person did. */
	asked_by?: string;
	/** The schedule whose run the start is: Don't trust pauses it. */
	schedule?: string;
	/** The Agent runs already, and moves to the provider once it is trusted. */
	moves?: boolean;
	/** The start can only be ended. */
	account_gone?: boolean;
	/** Where the start waits, when that is a server the computer has added. */
	server?: { id: string; name: string };
}

/** What `hub_open` carries of them. Absent from an older computer. */
export interface FolderQuestionWire {
	folder_questions?: HubFolderQuestion[];
	/** The computer takes an answer to them. */
	folder_answer?: boolean;
}

export interface HubFolderAnswerResult {
	hub_folder_answer_version: number;
	outcome: "trusted" | "ended" | "stale" | "phone_not_allowed" | "refused" | "unconfirmed" | "unknown";
}

export const folderQuestionCommands = {
	/**
	 * Trust the folder or end the start, on the computer that listed it, with
	 * what the card showed. The screen checks the owner before a Trust.
	 */
	hubFolderAnswer: (hubId: string, question: HubFolderQuestion, trust: boolean) =>
		invoke<HubFolderAnswerResult>("hub_folder_answer", {
			id: hubId,
			input: {
				operationId: question.operation_id,
				folder: question.folder,
				providerId: question.provider_id,
				account: question.account ?? null,
				server: question.server?.id ?? null,
				trust,
			},
		}),
};
