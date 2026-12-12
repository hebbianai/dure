// Which provider runs in a terminal session. Every surface that names one,
// and every action that depends on one, asks here.
import type { SessionRuntimeStoreSlice } from "@/lib/sessions/runtime/sessionRuntimeStoreSlice";
import type { Agent, Provider } from "@/types";

/** What the Host said of each session (SessionRuntimeStoreSlice). */
export type NamedProviders = Readonly<
	Pick<SessionRuntimeStoreSlice, "sessionAgent">
>;

/** The provider the Host named in the session. Null both when it found no
 * agent there and when it has not reported on the session yet. */
export function runningProvider(
	sessionId: string,
	state: NamedProviders,
): Provider | null {
	return state.sessionAgent[sessionId] ?? null;
}

/** Whether the session is an agent's: a provider runs in it, or an Agent is
 * registered on it. Anything else is a plain shell. */
export function sessionHasAgent(
	sessionId: string,
	state: NamedProviders & {
		readonly agents: readonly Pick<Agent, "sessionId">[];
	},
): boolean {
	return (
		runningProvider(sessionId, state) !== null ||
		state.agents.some((agent) => agent.sessionId === sessionId)
	);
}
