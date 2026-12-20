// SCM review store slice — the volatile diff review comments collected per
// agent worktree. Extracted from store.ts as a composition slice (precedent:
// sessionRuntimeStoreSlice); implementations moved verbatim so update and
// no-op semantics are unchanged.
import {
	createDiffComment,
	type DiffComment,
	markDeliveredMatching,
	type NewDiffComment,
	updateDiffCommentBody,
} from "@/lib/scm/review/diffComments";

export interface ScmReviewStoreSlice {
	/** diff 리뷰 코멘트 — 에이전트(워크트리)별. 모아서 에이전트에 회신한다.
	 *  휘발(persist 제외 — 리뷰 세션 단위 임시 노트). */
	diffComments: Record<string, DiffComment[]>;

	/** diff 리뷰 코멘트 추가 — 생성된 코멘트를 돌려준다. */
	addDiffComment: (input: NewDiffComment) => DiffComment;
	/** 코멘트 본문 수정(edit-clears-sent). */
	updateDiffComment: (agentId: string, commentId: string, body: string) => void;
	removeDiffComment: (agentId: string, commentId: string) => void;
	/** 전달 스냅샷과 일치하는 코멘트에 sentAt를 찍는다. */
	markDiffCommentsSent: (
		agentId: string,
		snapshot: readonly { id: string; body: string }[],
		now: number,
	) => void;
}

type SliceSet = (
	updater: (
		state: ScmReviewStoreSlice,
	) => ScmReviewStoreSlice | Partial<ScmReviewStoreSlice>,
) => void;

export function createScmReviewStoreSlice(set: SliceSet): ScmReviewStoreSlice {
	return {
		diffComments: {},

		addDiffComment: (input) => {
			const comment = createDiffComment(input);
			set((s) => ({
				diffComments: {
					...s.diffComments,
					[input.agentId]: [...(s.diffComments[input.agentId] ?? []), comment],
				},
			}));
			return comment;
		},
		updateDiffComment: (agentId, commentId, body) =>
			set((s) => {
				const list = s.diffComments[agentId];
				if (!list) return {};
				return {
					diffComments: {
						...s.diffComments,
						[agentId]: list.map((c) =>
							c.id === commentId ? updateDiffCommentBody(c, body) : c,
						),
					},
				};
			}),
		removeDiffComment: (agentId, commentId) =>
			set((s) => {
				const list = s.diffComments[agentId];
				if (!list) return {};
				return {
					diffComments: {
						...s.diffComments,
						[agentId]: list.filter((c) => c.id !== commentId),
					},
				};
			}),
		markDiffCommentsSent: (agentId, snapshot, now) =>
			set((s) => {
				const list = s.diffComments[agentId];
				if (!list) return {};
				return {
					diffComments: {
						...s.diffComments,
						[agentId]: markDeliveredMatching(list, snapshot, now),
					},
				};
			}),
	};
}
