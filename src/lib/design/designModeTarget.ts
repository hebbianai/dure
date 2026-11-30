/**
 * Which agent a Design Mode capture goes to (pure decision).
 *
 * The default follows the order the sidebar shows. With several agents open
 * nothing says which one the person means, so the choice says how weak its
 * basis is and the card asks them to check it. The candidate list comes back
 * too, so the person can pick another target.
 */

export interface AgentTargetCandidate {
	id: string;
	name: string;
	provider: string;
}

export interface AgentTargetChoice {
	/** The default target. Absent when there is nowhere to send, and the
	 *  caller must say so. */
	defaultId?: string;
	candidates: AgentTargetCandidate[];
	/** What the default rests on, so the UI can tell a sure target from a
	 *  first-in-list guess. */
	reason: "only_candidate" | "first_candidate" | "none";
}

export function chooseAgentTarget(input: {
	candidates: readonly AgentTargetCandidate[];
}): AgentTargetChoice {
	const candidates = [...input.candidates];
	if (candidates.length === 0) {
		return { candidates, reason: "none" };
	}
	// One agent is the answer. With several, offer the first but flag the weak
	// basis: the UI has to make the choice visible so a capture never lands in
	// the wrong pane silently.
	return {
		defaultId: candidates[0].id,
		candidates,
		reason: candidates.length === 1 ? "only_candidate" : "first_candidate",
	};
}
