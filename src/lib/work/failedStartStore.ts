// The failed starts of Work's rows, by row key. The main window's listing
// reads them (`workAgentListing.ts`); the row, its menu and the line over the
// conversation's box show the same one and run its two ways out.
import { create } from "zustand";
import { providerRefusal, startStepSentence } from "@/lib/agents/startStepWords";
import { currentLang, t } from "@/lib/i18n";
import { sameDureBackendRouteAuthority } from "@/lib/ipc/dureBackendRoute";
import { errorMessage } from "@/lib/payloadGuards";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import { showErrorToast } from "@/lib/toast";
import { type FailedStart, removeStart, retryStart } from "@/lib/work/failedStart";

/** An agent that has not started, as its start's record names it. */
type StartingAgent = Pick<FailedStart, "agentId" | "name" | "unlisted">;

/** A schedule whose run waits for the person's answer about its folder. No
 * Work row shows it: it has no conversation. */
export interface WaitingSchedule {
	readonly scheduleId: string;
	readonly name: string;
	readonly provider: string;
	readonly sinceMs: number;
}

type AnsweredStart = Pick<FailedStart, "authority" | "operationId" | "lastSequence" | "login">;

/** A later attempt, even with the same account, can fail again. */
export function startLoginAnswered(start: FailedStart, answered?: AnsweredStart): boolean {
	return !!start.login && !!answered && start.operationId === answered.operationId &&
		start.lastSequence === answered.lastSequence && start.login.provider === answered.login?.provider &&
		start.login.referenceId === answered.login.referenceId &&
		sameDureBackendRouteAuthority(start.authority, answered.authority);
}

interface FailedStartState {
	readonly starts: ReadonlyMap<string, FailedStart>;
	/** A successful sign-in answers these receipts, even if the feed repeats them. */
	readonly answered: ReadonlyMap<string, AnsweredStart>;
	/** Rows whose start waits for the person's answer about its folder. */
	readonly waits: ReadonlyMap<string, StartingAgent>;
	/** By the agent the waiting run would start. */
	readonly schedules: ReadonlyMap<string, WaitingSchedule>;
	/** Changes when those answers may have: the starts under way are read again. */
	readonly questions: object;
	/** Rows whose start is being tried again or removed. */
	readonly busy: ReadonlySet<string>;
	/** The row whose removal the person is asked to confirm. */
	readonly confirming: string | null;
	/** Rows to read again now. */
	readonly again: { readonly key: string } | null;
	keep(key: string, start: FailedStart | undefined, waits?: StartingAgent): void;
	questionsChanged(schedules?: ReadonlyMap<string, WaitingSchedule>): void;
	ask(key: string | null): void;
	signedIn(start: FailedStart): void;
	/** Goes on with the row's start, on the backend `profile`. */
	retry(key: string, profile: string): Promise<void>;
	/** Ends the row's start; whether it did. */
	remove(key: string): Promise<boolean>;
}

/** The failed start a row shows. One whose agent is listed after all has none,
 * before the listing reads it again. */
export function useFailedStart(row: { readonly key: string; readonly agent?: unknown }): FailedStart | undefined {
	return useFailedStarts((state) => (row.agent ? undefined : state.starts.get(row.key)));
}

/** Whether a row's start waits for the person's answer about its folder. */
export function useStartWaits(row: { readonly key: string; readonly agent?: unknown }): boolean {
	return useFailedStarts((state) => !row.agent && state.waits.has(row.key));
}

/** The row and name of an agent that has not started, by its id: the one that
 * waits before the one that failed, should two backends share the id. */
export function startingAgent({ starts, waits }: Pick<FailedStartState, "starts" | "waits">, agentId: string) {
	for (const [key, start] of [...waits, ...starts]) if (start.agentId === agentId) return { key, name: start.name };
	return undefined;
}

export const useFailedStarts = create<FailedStartState>()((set, get) => {
	const run = async (key: string, act: (start: FailedStart) => Promise<void>): Promise<boolean> => {
		const start = get().starts.get(key);
		if (!start || get().busy.has(key)) return false;
		set(({ busy }) => ({ busy: new Set(busy).add(key) }));
		try {
			await act(start);
			return true;
		} catch (cause) {
			const refusal = providerRefusal(cause);
			if (refusal) {
				const { profileId, target } = start.authority;
				const server = target.source === "ssh"
					? directConversations().getState().sources.find((source) => source.profile === profileId)?.server ?? target.remote.host
					: null;
				showErrorToast(startStepSentence({ ...refusal, providerId: refusal.providerId ?? start.step?.providerId }, server, t, currentLang()));
			} else showErrorToast(errorMessage(cause));
			return false;
		} finally {
			set(({ busy }) => ({ busy: new Set([...busy].filter((each) => each !== key)), again: { key } }));
		}
	};
	return {
		starts: new Map(),
		answered: new Map(),
		waits: new Map(),
		schedules: new Map(),
		questions: {},
		questionsChanged: (next) =>
			set(({ schedules }) => ({
				questions: {},
				schedules: next && JSON.stringify([...next]) !== JSON.stringify([...schedules]) ? next : schedules,
			})),
		busy: new Set(),
		confirming: null,
		again: null,
		keep: (key, start, waiting) =>
			set(({ starts, waits: before, confirming }) => {
				let waits = before;
				const held = before.get(key);
				if (held?.name !== waiting?.name || held?.agentId !== waiting?.agentId ||
					held?.unlisted?.sinceMs !== waiting?.unlisted?.sinceMs || held?.unlisted?.lead !== waiting?.unlisted?.lead)
					waits = new Map(waiting ? [...before, [key, waiting]] : [...before].filter(([each]) => each !== key));
				if (!start && !starts.has(key)) return { waits };
				const next = new Map(starts);
				if (start) next.set(key, start);
				else next.delete(key);
				return { starts: next, waits, confirming: !start && confirming === key ? null : confirming };
			}),
		ask: (confirming) => set({ confirming }),
		signedIn: (signed) => {
			const { login, authority } = signed;
			if (!login) return;
			set((state) => {
				const starts = new Map(state.starts);
				const answered = new Map(state.answered);
				let { confirming } = state;
				for (const [key, start] of starts) {
					// A child with no conversation waits only for that account. A
					// saved message must keep its own explicit retry and remove actions.
					if (start.unlisted) {
						if (start.login?.provider !== login.provider || start.login.referenceId !== login.referenceId ||
							!sameDureBackendRouteAuthority(start.authority, authority)) continue;
					} else if (!startLoginAnswered(start, signed)) continue;
					answered.set(key, { authority, login, operationId: start.operationId, lastSequence: start.lastSequence });
					if (!start.unlisted) continue;
					starts.delete(key);
					if (confirming === key) confirming = null;
				}
				return { starts, answered, confirming };
			});
		},
		retry: async (key, profile) => {
			await run(key, (start) => retryStart(profile, start));
		},
		remove: async (key) => {
			const removed = await run(key, removeStart);
			if (removed) get().keep(key, undefined);
			return removed;
		},
	};
});
