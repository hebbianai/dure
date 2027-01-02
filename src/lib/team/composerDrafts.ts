// What the person is still writing in this window: one draft for each
// conversation and thread, kept apart from the field it is written in, which
// goes whenever another conversation or tab shows. In memory only: nobody's
// unsent words are written to disk.
import { create } from "zustand";
import { PRIVATE_DETAILS } from "@/lib/team/teamNotices";
import type {
	ConversationKey,
	TeamDraftFile,
	TeamNotice,
	TeamPrincipal,
} from "@/lib/team/teamModel";

export interface ComposerDraft {
	body: string;
	/** A first message composed for Work itself stays there if the session
	 * changes. A resting terminal's draft can follow it on wake. */
	directOnly?: true;
	/** Who was picked as a mention; which of them the words still name is
	 * read from the words (`draftMentions`). */
	chosen: readonly TeamPrincipal[];
	files: readonly TeamDraftFile[];
	/** The message it replies to, by its number. Each choice is another
	 * object, so the field takes the focus again for the same message. */
	answers?: { readonly seq: number };
	/** It is on its way to the host: nothing changes it, or sends it again,
	 * until the host answered. */
	sending: boolean;
	/** What the host said of it last. */
	notice?: TeamNotice;
}

const EMPTY: ComposerDraft = { body: "", chosen: [], files: [], sending: false };

const isEmpty = (draft: ComposerDraft) =>
	!draft.body &&
	draft.chosen.length === 0 &&
	draft.files.length === 0 &&
	!draft.answers &&
	!draft.sending &&
	!draft.notice;

/** `next`, without the host's word about private details once it is not the
 * draft it was said of: another Send would say anew. */
const withWordOfSameDraft = (held: ComposerDraft | undefined, next: ComposerDraft): ComposerDraft =>
	next.notice?.reason === PRIVATE_DETAILS &&
	next.notice === held?.notice &&
	(next.body !== held.body || next.files !== held.files || next.answers !== held.answers)
		? { ...next, notice: undefined }
		: next;

export type DraftPlace = string;

export const draftPlace = (conversation: ConversationKey, threadRoot?: number): DraftPlace =>
	`${conversation}:${threadRoot ?? ""}`;

/** Where the first words to an agent are kept before it has a conversation:
 * they stay while another row shows. */
export const writeFirstPlace = (profile: string, agentId: string): DraftPlace => `first:${profile}\n${agentId}`;

interface ComposerDrafts {
	drafts: ReadonlyMap<DraftPlace, ComposerDraft>;
	change(place: DraftPlace, change: (draft: ComposerDraft) => Partial<ComposerDraft>): void;
	/** Moves an unsent draft into a newly-discovered empty box. Never overwrites
	 * an existing draft, never moves a send in flight, and never copies a notice. */
	move(from: DraftPlace, to: DraftPlace): void;
	/** Its field goes. A notice with nothing written beside it goes too. */
	leave(place: DraftPlace): void;
}

export const useComposerDrafts = create<ComposerDrafts>((set) => {
	const hold = (place: DraftPlace, next: (draft: ComposerDraft) => ComposerDraft) =>
		set((state) => {
			const held = state.drafts.get(place);
			const draft = withWordOfSameDraft(held, next(held ?? EMPTY));
			if (draft === held) return state;
			const drafts = new Map(state.drafts);
			if (isEmpty(draft)) drafts.delete(place);
			else drafts.set(place, draft);
			return { drafts };
		});
	return {
		drafts: new Map(),
		change: (place, change) => hold(place, (draft) => ({ ...draft, ...change(draft) })),
		move: (from, to) =>
			set((state) => {
				if (from === to || state.drafts.has(to)) return state;
				const first = state.drafts.get(from);
				if (!first || first.sending || first.notice || (!first.body && first.files.length === 0)) return state;
				const drafts = new Map(state.drafts);
				drafts.delete(from);
				drafts.set(to, first);
				return { drafts };
			}),
		leave: (place) =>
			hold(place, (draft) =>
				draft.body || draft.files.length > 0 || draft.answers || draft.sending ? draft : EMPTY,
			),
	};
});

/** The draft of one place, as it is now. */
export const draftAt = (state: Pick<ComposerDrafts, "drafts">, place: DraftPlace): ComposerDraft =>
	state.drafts.get(place) ?? EMPTY;

/** Carries an unsent first-message draft into a newly-discovered conversation's
 * empty composer box. */
export const carryFirstDraft = ({
	profile,
	agentId,
	key,
}: {
	profile: string;
	agentId: string;
	key: ConversationKey;
}): void => useComposerDrafts.getState().move(writeFirstPlace(profile, agentId), draftPlace(key));
