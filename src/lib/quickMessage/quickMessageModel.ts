// What the quick message box (#3098) offers and shows, read from Work's rows
// and the main window's drafts. No store is read here: the host hands in
// what it read.
import { draftFilesToAdd } from "@/lib/files/externalFileDrop";
import type {
	QuickDraft,
	QuickFileAdded,
	QuickQuote,
	QuickRecipient,
	QuickRecipientKind,
} from "@/lib/quickMessage/quickMessageProtocol";
import type { QuickPromptAgent } from "@/lib/quickMessage/quickMessagePrompt";
import { type ComposerDraft, type DraftPlace, draftPlace } from "@/lib/team/composerDrafts";
import type { MessageQuote } from "@/lib/team/messageQuote";
import { conversationKey, type TeamDraftFile, type TeamNotice } from "@/lib/team/teamModel";
import { workRowDetails } from "@/lib/work/conversationList";
import { writeFirstPlace } from "@/lib/work/sendWriteFirst";
import type { WorkConversationPlace } from "@/lib/work/workConversationStore";
import type { WorkListedRow } from "@/lib/work/workListedRows";
import type { WorkRowBox } from "@/lib/work/workRowBox";

/** A recipient, with where the main window keeps its draft and sends it. */
export interface QuickTarget {
	recipient: QuickRecipient;
	/** The backend it is on. */
	profile: string;
	/** Where Work's box keeps its draft: absent for one only Work writes to,
	 * and for one whose draft is its own composer's (`prompt`). */
	place?: DraftPlace;
	/** The person's conversation with it, for a `message` recipient. */
	conversation?: WorkConversationPlace;
	/** The app's agent, when the app runs it. */
	agentId?: string;
	/** The agent whose own composer takes the box's words, for a `prompt`
	 * recipient: a terminal agent's, or a Chat agent's. */
	prompt?: QuickPromptAgent;
}

const KIND: Record<WorkRowBox, QuickRecipientKind> = {
	conversation: "message",
	writeFirst: "first",
	agentWork: "prompt",
};

/** Work's rows as the box's recipients, in Work's order and named as the
 * menu bar item names them: a name that two rows share says what tells
 * them apart. One whose conversation's workspace is not reached yet opens
 * in Work, as one whose own box only Work shows: an agent's own work that
 * Work shows no composer for. */
export function quickTargets(
	rows: readonly WorkListedRow[],
	{
		boxOf,
		promptOf,
		filesOn,
		withDetail,
	}: {
		boxOf(row: WorkListedRow): WorkRowBox;
		/** The agent of an `agentWork` row whose column in Work shows the
		 * agent's own composer; none where it shows the terminal alone, an
		 * ended or signed-out session, or a composer the box does not run,
		 * and none for an agent whose Host has finished no turn or whose
		 * draft left this window. A Chat agent's column shows its Chat
		 * composer: none once its runtime ended, or while nothing says how it
		 * is and the box does not write to it already. */
		promptOf(row: WorkListedRow): QuickPromptAgent | undefined;
		/** The backend keeps files sent with messages. */
		filesOn(profile: string): boolean;
		/** A row's name and what tells it from another of that name. */
		withDetail(name: string, detail: string): string;
	},
): QuickTarget[] {
	const details = workRowDetails(rows);
	return rows.map((row) => {
		const told = details.get(row.key) ?? [];
		const detail = told.slice(1).reduce(withDetail, told[0] ?? "");
		let kind = KIND[boxOf(row)];
		const prompt = kind === "prompt" ? promptOf(row) : undefined;
		if (kind === "message" && !row.place) kind = "opensInDure";
		if (kind === "first" && row.agentId === undefined) kind = "opensInDure";
		if (kind === "prompt" && !prompt) kind = "opensInDure";
		const recipient: QuickRecipient = {
			id: row.key,
			name: row.name,
			...(detail ? { detail } : {}),
			...(row.provider ? { provider: row.provider as QuickRecipient["provider"] } : {}),
			waits: row.waits,
			kind,
			files: kind === "prompt" ? prompt?.files === true : (kind === "message" || kind === "first") && filesOn(row.profile),
		};
		const target: QuickTarget = {
			recipient,
			profile: row.profile,
			...(row.agentId === undefined ? {} : { agentId: row.agentId }),
		};
		if (kind === "prompt" && prompt) return { ...target, prompt };
		if (kind === "message" && row.place) {
			return { ...target, conversation: row.place, place: draftPlace(conversationKey(row.place.organization, row.place.conversation)) };
		}
		if (kind === "first" && row.agentId !== undefined) {
			return { ...target, place: writeFirstPlace(row.profile, row.agentId) };
		}
		return target;
	});
}

/** The recipient the box shows: the one last picked or sent to while it is
 * still listed and can be written to here, else none. Never another. */
export function chosenTarget(targets: readonly QuickTarget[], last: string | undefined): QuickTarget | undefined {
	if (last === undefined) return undefined;
	const target = targets.find((each) => each.recipient.id === last);
	return target?.place || target?.prompt ? target : undefined;
}

/** The message a draft answers, as the box shows it: `name` says who wrote
 * it. */
export function quickQuote(quote: MessageQuote, name: (author: string) => string): QuickQuote {
	return quote.is === "words" ? { is: "words", name: name(quote.author), words: quote.words } : { is: quote.is };
}

/** The chosen recipient's draft as the box shows it: its files by the host's
 * ids, without their bytes. */
export function quickDraft(
	draft: ComposerDraft,
	{
		fileId,
		quote,
		notice,
	}: {
		fileId(file: TeamDraftFile): string;
		quote?: QuickQuote;
		/** What the box says beside the draft's own notice. */
		notice?: TeamNotice;
	},
): QuickDraft {
	const said = draft.notice ?? notice;
	return {
		body: draft.body,
		files: draft.files.map((file) => ({
			id: fileId(file),
			fileName: file.fileName,
			mediaType: file.mediaType,
			bytes: file.bytes,
		})),
		sending: draft.sending,
		...(said ? { notice: said } : {}),
		...(draft.answers && quote ? { quote } : {}),
	};
}

/** The box's files as the draft takes them, under the draft's limits (which
 * throw), each `named` by the box's own id unless the draft has one such. */
export function quickFilesToAdd(
	current: readonly TeamDraftFile[],
	added: readonly QuickFileAdded[],
	idOf: (file: TeamDraftFile) => string,
): { files: TeamDraftFile[]; named: [TeamDraftFile, string][] } {
	const files = draftFilesToAdd(
		current,
		added.map(({ fileName, mediaType, bytes, dataB64 }): TeamDraftFile => ({ fileName, mediaType, bytes, dataB64 })),
	);
	const used = new Set(current.map(idOf));
	const named = files.flatMap((file, at): [TeamDraftFile, string][] => {
		const id = added[at]?.id;
		return id === undefined || used.has(id) ? [] : [[file, id]];
	});
	return { files, named };
}
