import { create } from "zustand";
import { managedBackendProfileId } from "@/lib/agents/agentBackendProfile";
import type { NativeAgentInputFailure } from "@/lib/agents/chat/nativeAgentInputFailure";
import type { NativeAgentRequestAnswer } from "@/lib/agents/chat/nativeAgentPendingRequest";
import {
	type AgentQuestionRequest,
	answerableQuestion,
	type PendingQuestion,
	pendingQuestion,
} from "@/lib/agents/questionRequest";
import type { NativeAgentQuestionAnswer } from "@/lib/ipc/dureAgentNativeInput";
import { backendProfileDeclares } from "@/lib/ipc/dureBackendProfiles";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import type { Agent } from "@/types";

/** What this window holds of a person's answers to all questions a native
 * agent asks at once (#2359): what they chose and wrote so far, and what
 * became of it. One entry per agent, for one question of one terminal
 * generation, so nothing of it reaches another question. It is kept apart
 * from the card, which goes whenever another conversation shows, and in
 * memory only. */

/** What the person chose and wrote, by each question's place in the ask. */
export interface NativeAgentQuestionDraft {
	readonly selections: Readonly<Record<number, ReadonlySet<number>>>;
	readonly ownWords: Readonly<Record<number, string>>;
}

export interface NativeAgentQuestionAnswering {
	readonly terminalEpoch: string;
	readonly question: PendingQuestion;
	readonly draft: NativeAgentQuestionDraft;
	/** What became of the answers sent from this window; `answered` when the
	 * Host said that someone answered first. */
	readonly outcome?:
		| { readonly state: "sending" }
		/** The Host took them; `late` once the question is still open then. */
		| { readonly state: "sent"; readonly atMs: number; readonly late?: true }
		| {
				readonly state: "answered";
				readonly atMs: number;
				/** The card has said so for a while. */
				readonly said?: true;
		  }
		| { readonly state: "failed"; readonly failure: NativeAgentInputFailure };
	/** The backend predates these answers. */
	readonly olderBackend?: true;
}

/** A direct SSH attachment has no backend to take even a single key. */
export type QuestionBackend = "none" | "older" | "current";

/** What a backend lists when it passes on the answers to all questions of an
 * ask at once. */
export const ANSWER_QUESTIONS_CAPABILITY =
	"agent_runtime.native.answer_questions.v1";

/** How long a question may stay open after its answers were sent, or after
 * someone else answered it, before the card leads to the terminal. */
export const QUESTION_SETTLES_MS = 5_000;

export type NativeAgentQuestionStage =
	/** The Host takes the answers. */
	| "open"
	| "sending"
	| "sent"
	/** The question is still open although its answers were sent. */
	| "not_taken"
	/** Someone answered first. */
	| "answered"
	/** The answers were refused, and only the terminal takes one now. */
	| "failed"
	/** No answer is taken here any more; what the person wrote still shows. */
	| "terminal";

const NOTHING: NativeAgentQuestionDraft = { selections: {}, ownWords: {} };

const hasOwnWords = ({ ownWords }: NativeAgentQuestionDraft) =>
	Object.values(ownWords).some((words) => words.trim() !== "");

const hasDraft = (draft: NativeAgentQuestionDraft) =>
	Object.values(draft.selections).some((picked) => picked.size > 0) ||
	hasOwnWords(draft);

/** A receipt may be missing even though the Host took the answers. */
export function answerUnconfirmed(failure: NativeAgentInputFailure | undefined) {
	return (
		failure?.code === "agent_runtime_native_answer_unconfirmed" ||
		failure?.code === "backend_request_deadline_exceeded"
	);
}

/** An approval or choice cannot send a key without a backend, or send it
 * again when the first key may already have reached the terminal. */
export function nativeAgentKeyStage(
	attentionId: string,
	backend: QuestionBackend,
	answer: NativeAgentRequestAnswer | undefined,
): "failed" | "terminal" | undefined {
	if (answer?.attentionId === attentionId && answerUnconfirmed(answer.failure)) {
		return "failed";
	}
	return backend === "none" ? "terminal" : undefined;
}

/** The question shown and where its answers stand. `pending` is the one the
 * agent waits on now; without one, the question whose answers are on their
 * way, or that someone else answered, still says how that ended. */
export function nativeAgentQuestionStage(
	runtime: HmuxAgentRuntimeState | undefined,
	pending: PendingQuestion | undefined,
	backend: QuestionBackend,
	answering: NativeAgentQuestionAnswering | undefined,
	requestAnswer: NativeAgentRequestAnswer | undefined,
): { question?: PendingQuestion; stage?: NativeAgentQuestionStage } {
	const held =
		answering &&
		answering.terminalEpoch === runtime?.terminalEpoch &&
		runtime.lifecycle === "running" &&
		(!pendingQuestion(runtime) ||
			answering.question.attentionId === runtime.attentionId)
			? answering
			: undefined;
	const outcome = held?.outcome;
	if (outcome?.state === "sending") {
		return { question: held?.question, stage: "sending" };
	}
	if (outcome?.state === "answered" && !outcome.said) {
		return { question: held?.question, stage: "answered" };
	}
	// A lost receipt can arrive before or after the Host moves on.
	if (
		outcome?.state === "failed" &&
		answerUnconfirmed(outcome.failure) &&
		(pending || !runtime?.attentionId)
	) {
		return { question: pending ?? held?.question, stage: "failed" };
	}
	if (!pending) return {};
	const as = (stage?: NativeAgentQuestionStage) => ({
		question: pending,
		...(stage ? { stage } : {}),
	});
	if (outcome?.state === "sent") {
		return as(outcome.late ? "not_taken" : "sent");
	}
	const keyStage = nativeAgentKeyStage(pending.attentionId, backend, requestAnswer);
	if (keyStage) return as(keyStage);
	if (
		pending.request.takesAnswers &&
		backend === "current" &&
		!held?.olderBackend
	) {
		return as("open");
	}
	// No answers are taken here, or not any more: the hook that waited for them
	// may be gone, which says nothing about who answered. A choice can still go
	// as a key; own words cannot, and stay to be read.
	if (
		answerableQuestion(pending.request) &&
		!(held && hasOwnWords(held.draft))
	) {
		return as();
	}
	if (outcome?.state === "failed") return as("failed");
	return as(held && hasDraft(held.draft) ? "terminal" : undefined);
}

/** Whether what is held is over: the agent waits on that question no more, and
 * nothing is left to say of it. */
export function nativeAgentQuestionOver(
	runtime: HmuxAgentRuntimeState,
	{ terminalEpoch, question, outcome }: NativeAgentQuestionAnswering,
): boolean {
	if (runtime.terminalEpoch !== terminalEpoch) return true;
	if (runtime.attentionId === question.attentionId) return false;
	return (
		runtime.attentionId !== undefined ||
		!(
			outcome?.state === "sending" ||
			(outcome?.state === "answered" && !outcome.said)
		)
	);
}

/** One entry per question in the ask's order, each text as the Host holds it;
 * undefined while a question has no answer yet. */
export function nativeAgentQuestionAnswers(
	{ questions }: AgentQuestionRequest,
	{ selections, ownWords }: NativeAgentQuestionDraft,
): readonly NativeAgentQuestionAnswer[] | undefined {
	const answers = questions.map((question, index) => {
		const picked = selections[index];
		const words = question.otherAnswer ? ownWords[index] : undefined;
		return {
			question: question.exactQuestion ?? question.question,
			labels: question.options
				.filter((_, option) => picked?.has(option))
				.map(({ label, exactLabel }) => exactLabel ?? label),
			...(words?.trim() ? { ownWords: words } : {}),
		};
	});
	return answers.every(
		({ labels, ownWords: words }) => labels.length > 0 || words !== undefined,
	)
		? answers
		: undefined;
}

interface NativeAgentQuestionAnswerings {
	readonly byAgent: ReadonlyMap<string, NativeAgentQuestionAnswering>;
	/** Holds `question`, which the Host takes answers to now. Another question
	 * before it goes, with all that was written for it. */
	open(agentId: string, terminalEpoch: string, question: PendingQuestion): void;
	/** Changes the entry of the question `attentionId`, and no other's. */
	change(
		agentId: string,
		attentionId: string,
		change: (
			held: NativeAgentQuestionAnswering,
		) => Partial<NativeAgentQuestionAnswering>,
	): void;
	close(agentId: string, attentionId: string): void;
}

/** A backend of unknown age is tried once. A missing capability discovered
 * on sending is kept with that question (`olderBackend`). */
export function questionBackendOf(
	agent: Agent,
	{ profiles } = useBackendCompatibilityStore.getState(),
): QuestionBackend {
	const profileId = managedBackendProfileId(agent);
	if (!profileId) return "none";
	return profiles.some(({ id }) => id === profileId) &&
		!backendProfileDeclares(profileId, profiles, ANSWER_QUESTIONS_CAPABILITY)
		? "older"
		: "current";
}

/** Settings and Work offer saving only where the local app can write it. */
export function useResumeOptions(profileId: string | undefined) {
	return useBackendCompatibilityStore(({ profiles }) => {
		const profile = profileId ? profiles.find(({ id }) => id === profileId) : undefined;
		if (!profile?.offersResumeChoice) return "summary";
		return profileId === LOCAL_BACKEND_PROFILE && profile.remembersResumeChoice ? "remember" : "both";
	});
}

export const useNativeAgentQuestionAnswering =
	create<NativeAgentQuestionAnswerings>((set) => {
		const hold = (
			agentId: string,
			next: (
				held: NativeAgentQuestionAnswering | undefined,
			) => NativeAgentQuestionAnswering | undefined,
		) =>
			set((state) => {
				const held = state.byAgent.get(agentId);
				const kept = next(held);
				if (kept === held) return state;
				const byAgent = new Map(state.byAgent);
				if (kept) byAgent.set(agentId, kept);
				else byAgent.delete(agentId);
				return { byAgent };
			});
		return {
			byAgent: new Map(),
			open: (agentId, terminalEpoch, question) =>
				hold(agentId, (held) =>
					held?.question.attentionId === question.attentionId &&
					held.terminalEpoch === terminalEpoch
						? held
						: { terminalEpoch, question, draft: NOTHING },
				),
			change: (agentId, attentionId, change) =>
				hold(agentId, (held) =>
					held?.question.attentionId === attentionId
						? { ...held, ...change(held) }
						: held,
				),
			close: (agentId, attentionId) =>
				hold(agentId, (held) =>
					held?.question.attentionId === attentionId ? undefined : held,
				),
		};
	});

/** Whether a question one of `runtimes` still waits on holds words the person
 * wrote and has not sent, also while another conversation shows. */
export function hasUnsentQuestionWords(
	runtimes: readonly HmuxAgentRuntimeState[],
): boolean {
	return [...useNativeAgentQuestionAnswering.getState().byAgent.values()].some(
		(held) =>
			held.outcome?.state !== "sent" &&
			held.outcome?.state !== "answered" &&
			hasOwnWords(held.draft) &&
			runtimes.some(
				({ terminalEpoch, attentionId }) =>
					terminalEpoch === held.terminalEpoch &&
					attentionId === held.question.attentionId,
			),
	);
}

/** Picks an option as the Chat card does; beside several choices the person's
 * own words stay. */
export function withOption(
	draft: NativeAgentQuestionDraft,
	question: number,
	option: number,
	multiSelect: boolean,
): NativeAgentQuestionDraft {
	const picked = new Set(multiSelect ? draft.selections[question] : []);
	if (multiSelect && draft.selections[question]?.has(option)) {
		picked.delete(option);
	} else picked.add(option);
	return {
		selections: { ...draft.selections, [question]: picked },
		ownWords: multiSelect
			? draft.ownWords
			: { ...draft.ownWords, [question]: "" },
	};
}

/** Writes own words, which stand in place of a single choice. */
export function withOwnWords(
	draft: NativeAgentQuestionDraft,
	question: number,
	words: string,
	multiSelect: boolean,
): NativeAgentQuestionDraft {
	return {
		selections:
			words && !multiSelect
				? { ...draft.selections, [question]: new Set<number>() }
				: draft.selections,
		ownWords: { ...draft.ownWords, [question]: words },
	};
}
