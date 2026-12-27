import type { RecoveryProfile } from "@/lib/agents/accountRecoveryContract";
import { createAccountRecoveryClient } from "./dureAccountRecovery";

/** A slow computer must not keep the person's own choice off the screen. */
const WAIT_MS = 1_000;
/** Usage moves on, so an answer serves only the surfaces that ask together. */
const SHARED_MS = 60_000;

type Suggestion = Promise<RecoveryProfile | null>;
const asked = new Map<string, { stop: string; atMs: number; answer: Suggestion }>();

/** The account the Agent's backend takes first for a move after `stop`, or
 * null where it names none in time. The Agent's pane and its conversation in
 * Work ask for the same stop, and get one answer. */
export function limitMoveSuggestion(profileId: string, agentId: string, stop: string): Suggestion {
	const key = JSON.stringify([profileId, agentId]);
	const known = asked.get(key);
	const nowMs = Date.now();
	if (known?.stop === stop && nowMs - known.atMs < SHARED_MS) return known.answer;
	const late = new Promise<null>((resolve) => {
		setTimeout(() => resolve(null), WAIT_MS);
	});
	// An older backend fails with its missing capability.
	const answer = Promise.race([
		createAccountRecoveryClient(profileId).suggestion(agentId).catch(() => null),
		late,
	]);
	asked.set(key, { stop, atMs: nowMs, answer });
	return answer;
}
