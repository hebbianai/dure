// What the person is still writing in this window: one draft for each
// conversation and thread, kept apart from the field it is written in, which
// goes whenever another conversation or tab shows. In memory only: nobody's
// unsent words are written to disk.
import { create } from "zustand";
import {
	type ConversationKey,
	conversationOf,
	type OrganizationId,
	type TeamDraftFile,
	type TeamNotice,
	type TeamPrincipal,
} from "@/lib/team/teamModel";

export interface ComposerDraft {
	body: string;
	/** Who was picked as a mention; which of them the words still name is
	 * read from the words (`draftMentions`). */
	chosen: readonly TeamPrincipal[];
	files: readonly TeamDraftFile[];
	/** It is on its way to the host: nothing changes it, or sends it again,
	 * until the host answered. */
	sending: boolean;
	/** What the host said of it last. */
	notice?: TeamNotice;
}

const EMPTY: ComposerDraft = { body: "", chosen: [], files: [], sending: false };

const isEmpty = (draft: ComposerDraft) =>
	!draft.body && draft.chosen.length === 0 && draft.files.length === 0 && !draft.sending && !draft.notice;

/** Where something is written, from `draftPlace` alone. */
export type DraftPlace = string;

export function draftPlace(key: ConversationKey, threadRoot?: number): DraftPlace {
	const { organization, conversation } = conversationOf(key);
	return JSON.stringify([organization, conversation, threadRoot ?? null]);
}

const organizationOf = (place: DraftPlace) => (JSON.parse(place) as [OrganizationId])[0];

interface ComposerDrafts {
	drafts: ReadonlyMap<DraftPlace, ComposerDraft>;
	change(place: DraftPlace, change: (draft: ComposerDraft) => Partial<ComposerDraft>): void;
	/** Its field goes. A notice with nothing written beside it goes too. */
	leave(place: DraftPlace): void;
	/** This device is in these workspaces now: what was written in another
	 * can't be reached any more, and goes. */
	joined(organizations: Pick<ReadonlyMap<OrganizationId, unknown>, "has">): void;
}

export const useComposerDrafts = create<ComposerDrafts>((set) => {
	const hold = (place: DraftPlace, next: (draft: ComposerDraft) => ComposerDraft) =>
		set((state) => {
			const held = state.drafts.get(place);
			const draft = next(held ?? EMPTY);
			if (draft === held) return state;
			const drafts = new Map(state.drafts);
			if (isEmpty(draft)) drafts.delete(place);
			else drafts.set(place, draft);
			return { drafts };
		});
	return {
		drafts: new Map(),
		change: (place, change) => hold(place, (draft) => ({ ...draft, ...change(draft) })),
		leave: (place) =>
			hold(place, (draft) =>
				draft.body || draft.files.length > 0 || draft.sending ? draft : EMPTY,
			),
		joined: (organizations) =>
			set((state) => {
				const drafts = [...state.drafts].filter(([place]) => organizations.has(organizationOf(place)));
				return drafts.length === state.drafts.size ? state : { drafts: new Map(drafts) };
			}),
	};
});

/** The draft of one place, as it is now. */
export const draftAt = (state: Pick<ComposerDrafts, "drafts">, place: DraftPlace): ComposerDraft =>
	state.drafts.get(place) ?? EMPTY;
