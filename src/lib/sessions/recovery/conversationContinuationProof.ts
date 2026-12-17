import { create } from "zustand";
import { hmux } from "@/lib/ipc";
import { managedConversationId } from "@/lib/sessions/managed/managedConversationIdentity";
import type { Agent } from "@/types";

/** Whether the Host of a running Agent itself says which conversation its
 * session is on. A saved conversation ID is a candidate; only the Host's
 * answer lets a surface switch to that Agent by itself. */
export type ContinuationProof = "checking" | "proven" | "unproven";

type InspectIdentity = typeof hmux.inspectManagedConversationIdentity;

/** A provider that is still starting has not named its conversation yet. The
 * retries cover that start; after them the Agent is offered, not followed. */
const RETRY_DELAYS_MS = [1_000, 3_000, 10_000, 30_000] as const;

export const useContinuationProofs = create<{
	readonly proofs: Readonly<Record<string, ContinuationProof>>;
}>(() => ({ proofs: {} }));

function proofSubject(agent: Agent) {
	const binding = agent.runtimeBinding;
	const conversationId = managedConversationId(agent);
	return binding?.runtime === "hmux_managed_v1" &&
		binding.source === "local" &&
		conversationId
		? {
				key: JSON.stringify([
					binding.workspaceId,
					binding.sessionId,
					conversationId,
				]),
				conversationId,
				request: {
					sessionId: binding.sessionId,
					workspaceId: binding.workspaceId,
					providerId: agent.provider,
					cwd: agent.worktreePath,
				},
			}
		: undefined;
}

export function continuationProof(
	proofs: Readonly<Record<string, ContinuationProof>>,
	agent: Agent,
): ContinuationProof {
	const subject = proofSubject(agent);
	return subject ? (proofs[subject.key] ?? "checking") : "unproven";
}

/** Asks the Agent's Host once per session and conversation. It reads and
 * never starts, stops or writes to a session. */
export function proveContinuation(
	agent: Agent,
	inspect: InspectIdentity = hmux.inspectManagedConversationIdentity,
): void {
	const subject = proofSubject(agent);
	if (!subject || subject.key in useContinuationProofs.getState().proofs) {
		return;
	}
	const { key, conversationId, request } = subject;
	const settle = (proof: ContinuationProof) =>
		useContinuationProofs.setState(({ proofs }) => ({
			proofs: { ...proofs, [key]: proof },
		}));
	const attempt = async (retry: number): Promise<void> => {
		try {
			const identity = await inspect(request);
			// Another conversation is an answer, not a failure to ask again about.
			settle(
				identity.conversationId === conversationId ? "proven" : "unproven",
			);
		} catch {
			settle("unproven");
			const delay = RETRY_DELAYS_MS[retry];
			if (delay !== undefined) {
				setTimeout(() => void attempt(retry + 1), delay);
			}
		}
	};
	settle("checking");
	void attempt(0);
}
