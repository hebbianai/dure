import { create } from "zustand";
import { hmux } from "@/lib/ipc";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import { listContinuingAgent } from "@/lib/sessions/recovery/unlistedContinuation";
import type { Agent } from "@/types";

/** Whether another live session holds an ended Agent's conversation, from
 * Hmux's own ledger on this computer:
 * - `checking`: not answered yet. Offer nothing meanwhile.
 * - `clear`: no session this app does not list holds it, or nobody can say,
 *   as on Windows. A resume then finds out.
 * - `held`: one does, and the app could not list its Agent. */
export type ConversationWriterCheck = "checking" | "clear" | "held";

export const useConversationWriterChecks = create<{
	readonly checks: Readonly<Record<string, ConversationWriterCheck>>;
}>(() => ({ checks: {} }));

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

const inFlight = new Map<string, Promise<void>>();

/** Asks once for each session that ended; `again` asks anew, after a refused
 * resume or while a session the app could not list still holds it. It reads
 * one ledger entry and asks no Host. */
export function checkConversationWriter(
	agent: Agent,
	{ again = false } = {},
	{ readWriter, list } = dependencies,
): Promise<void> {
	const subject = checkSubject(agent);
	if (!subject) return Promise.resolve();
	const { key, conversationId, sessionId } = subject;
	const running = inFlight.get(key);
	if (running) return running;
	if (!again && key in useConversationWriterChecks.getState().checks) {
		return Promise.resolve();
	}
	const settle = (check: ConversationWriterCheck) =>
		useConversationWriterChecks.setState(({ checks }) =>
			checks[key] === check ? {} : { checks: { ...checks, [key]: check } },
		);
	const check = (async () => {
		let held = false;
		try {
			const writer = await readWriter({
				providerId: agent.provider,
				conversationId,
			});
			held = writer !== null && writer.sessionId !== sessionId;
			if (held && writer) held = !(await list(agent, conversationId, writer));
		} catch {
			// The ledger could not be read: say nothing about a holder. Once it
			// named one, a listing that fails leaves it held.
		}
		settle(held ? "held" : "clear");
	})().finally(() => inFlight.delete(key));
	inFlight.set(key, check);
	return check;
}
