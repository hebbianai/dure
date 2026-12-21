import { create } from "zustand";
import { hmux } from "@/lib/ipc";
import type { HmuxConversationWriter } from "@/lib/ipc/hmuxContracts";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import { listContinuingAgent } from "@/lib/sessions/recovery/unlistedContinuation";
import type { Agent } from "@/types";

/** Whether another session holds an ended Agent's conversation, from Hmux's
 * own ledger on this computer:
 * - `checking`: not answered yet. Offer nothing meanwhile.
 * - `clear`: no session this app does not list holds it, or nobody could say
 *   from the start, as on Windows. A resume then finds out.
 * - `claimed`: another create claimed the conversation, not running yet.
 * - `held`: another running session holds it, and the app could not list its
 *   Agent. */
export type ConversationWriterCheck = "checking" | "clear" | "claimed" | "held";

export interface ConversationWriterHolder {
	readonly sessionId: string;
	readonly workspaceId: string;
}

export const useConversationWriterChecks = create<{
	readonly checks: Readonly<Record<string, ConversationWriterCheck>>;
	readonly holders?: Readonly<Record<string, ConversationWriterHolder>>;
	readonly revisions?: Readonly<Record<string, number>>;
}>(() => ({ checks: {}, holders: {}, revisions: {} }));

const dependencies = {
	readWriter: hmux.conversationWriter,
	list: listContinuingAgent,
};

function checkSubject(agent: Agent) {
	const binding = agent.runtimeBinding;
	const conversationId = managedConversationId(agent);
	const backendProfileId =
		(binding?.runtime === "hmux_managed_v1" && binding.backendProfileId) ||
		agent.canonicalSpawn?.backendProfileId ||
		"local";
	return binding?.runtime === "hmux_managed_v1" &&
		binding.source === "local" &&
		backendProfileId === "local" &&
		conversationId
		? {
				key: JSON.stringify([agent.id, binding.sessionId, conversationId]),
				conversationId,
				sessionId: binding.sessionId,
			}
		: undefined;
}

/** The answer so far for an ended Agent. One this computer's Hmux cannot speak
 * for is clear. */
export function conversationWriterCheck(
	checks: Readonly<Record<string, ConversationWriterCheck>>,
	agent: Agent,
): ConversationWriterCheck {
	const subject = checkSubject(agent);
	return subject ? (checks[subject.key] ?? "checking") : "clear";
}

/** The running session on this computer that holds the conversation when the
 * app could not list its Agent, or undefined otherwise. */
export function conversationWriterHolder(
	holders: Readonly<Record<string, ConversationWriterHolder>> | undefined,
	agent: Agent,
): ConversationWriterHolder | undefined {
	const subject = checkSubject(agent);
	return subject ? holders?.[subject.key] : undefined;
}

/** Monotonic count of completed ledger reads for `agent`'s ended session. */
export function conversationWriterRevision(
	revisions: Readonly<Record<string, number>> | undefined,
	agent: Agent,
): number {
	const subject = checkSubject(agent);
	return subject ? (revisions?.[subject.key] ?? 0) : 0;
}

/** Which ended session an answer is about, or undefined when this computer's
 * Hmux cannot speak for the Agent. */
export function conversationWriterSubject(agent: Agent): string | undefined {
	return checkSubject(agent)?.key;
}

const inFlight = new Map<string, Promise<void>>();

/** Agents whose own Resume runs now. The session it starts is theirs, and the
 * app learns its ID only at the end: an answer meanwhile would take it for
 * another one's. */
const resuming = new Map<string, number>();

/** Leaves an Agent's answer alone until the returned function is called. */
export function pauseConversationWriterChecks(agentId: string): () => void {
	resuming.set(agentId, (resuming.get(agentId) ?? 0) + 1);
	return () => {
		const left = (resuming.get(agentId) ?? 1) - 1;
		if (left > 0) resuming.set(agentId, left);
		else resuming.delete(agentId);
	};
}

/** Asks once for each session that ended; `again` asks anew, after a refused
 * resume or while a person looks at it (useConversationContinuation). It reads
 * one ledger entry and asks no Host. */
export function checkConversationWriter(
	agent: Agent,
	{ again = false } = {},
	{ readWriter, list } = dependencies,
): Promise<void> {
	const subject = checkSubject(agent);
	if (!subject || resuming.has(agent.id)) return Promise.resolve();
	const { key, conversationId, sessionId } = subject;
	const running = inFlight.get(key);
	if (running) return running;
	if (!again && key in useConversationWriterChecks.getState().checks) {
		return Promise.resolve();
	}
	const settle = (
		next: (last?: ConversationWriterCheck) => {
			readonly check: ConversationWriterCheck;
			readonly holder?: ConversationWriterHolder;
			readonly answered: boolean;
		},
	) =>
		useConversationWriterChecks.setState((state) => {
			if (resuming.has(agent.id)) return {};
			const { check, holder, answered } = next(state.checks[key]);
			const prevHolders = state.holders ?? {};
			const prevHolder = prevHolders[key];
			const sameHolder =
				prevHolder?.sessionId === holder?.sessionId &&
				prevHolder?.workspaceId === holder?.workspaceId;
			const prevRevisions = state.revisions ?? {};
			const nextRevision = (prevRevisions[key] ?? 0) + (answered ? 1 : 0);
			if (
				state.checks[key] === check &&
				sameHolder &&
				(prevRevisions[key] ?? 0) === nextRevision
			) {
				return {};
			}
			const nextHolders = { ...prevHolders };
			if (holder) nextHolders[key] = holder;
			else delete nextHolders[key];
			return {
				checks: { ...state.checks, [key]: check },
				holders: nextHolders,
				revisions: { ...prevRevisions, [key]: nextRevision },
			};
		});
	const check = (async () => {
		let writer: HmuxConversationWriter | null;
		try {
			writer = await readWriter({ providerId: agent.provider, conversationId });
		} catch {
			// A failed read is no news: what was known last still stands.
			settle((last) => ({
				check: last ?? "clear",
				holder:
					last === "held"
						? useConversationWriterChecks.getState().holders?.[key]
						: undefined,
				answered: false,
			}));
			return;
		}
		if (writer === null || writer.sessionId === sessionId) {
			settle(() => ({ check: "clear", answered: true }));
			return;
		}
		if (writer.running === false) {
			settle(() => ({ check: "claimed", answered: true }));
			return;
		}
		// Once the ledger names a running holder, a listing that fails leaves it held.
		const listed = await list(agent, conversationId, writer).catch(() => false);
		settle(() =>
			listed
				? { check: "clear", answered: true }
				: {
						check: "held",
						holder: {
							sessionId: writer.sessionId,
							workspaceId: writer.workspaceId,
						},
						answered: true,
					},
		);
	})().finally(() => inFlight.delete(key));
	inFlight.set(key, check);
	return check;
}
