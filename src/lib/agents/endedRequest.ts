/** What a surface remembers of the approval or question whose card it
 * showed, so that a request that ended without an answer closes with one
 * sentence instead of leaving without a word (#3085). A request that leaves
 * while the session that asked it runs on was answered, here, in the
 * terminal or on another surface, and needs no word: every surface reads the
 * same pending request and drops its card. One that leaves because its
 * session ended or a restart replaced it was answered by no one.
 * This module imports nothing, so the phone's build can share it. */

/** A request whose card is shown, in the session generation that asked it:
 * a native agent's terminal generation, a Chat Agent's runtime generation. */
interface ShownRequest {
	readonly requestId: string;
	readonly generation: string;
}

/** The request last shown, and whether it ended without an answer. */
export interface ShownRequestMemory extends ShownRequest {
	readonly ended?: true;
}

/** What the surface observes now of the agent's requests. */
export interface RequestsObserved {
	/** The request whose card is shown now. */
	readonly shown?: ShownRequest;
	/** Every request the agent still waits on, shown here or not, such as
	 * one this surface answered that the agent has yet to take. */
	readonly pending: readonly string[];
	/** The session generation running now; absent while nothing is
	 * observed, which says nothing of how a request ended. */
	readonly generation?: string;
	/** The session is seen to have ended. */
	readonly exited: boolean;
}

/** The memory after `observed`: the request shown now, else the one shown
 * before while it is pending or ended, and nothing once it was answered. A
 * runtime this surface can't see now is never taken for one that ended. */
export function rememberShownRequest(
	memory: ShownRequestMemory | undefined,
	observed: RequestsObserved,
): ShownRequestMemory | undefined {
	if (observed.shown) {
		return memory?.requestId === observed.shown.requestId &&
			memory.generation === observed.shown.generation &&
			!memory.ended
			? memory
			: observed.shown;
	}
	if (
		!memory ||
		memory.ended ||
		observed.generation === undefined ||
		observed.pending.includes(memory.requestId)
	) {
		return memory;
	}
	return observed.exited || observed.generation !== memory.generation
		? { ...memory, ended: true }
		: undefined;
}
