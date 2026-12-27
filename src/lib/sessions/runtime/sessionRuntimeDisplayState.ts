import {
	type AgentDisplayState,
	hostActivityDisplayState,
} from "@/lib/agents/agentStateModel";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";

/** What a session surface shows for a Host-observed session. */
export type SessionRuntimeDisplayState =
	| Extract<AgentDisplayState, "exited">
	| ReturnType<typeof hostActivityDisplayState>;

/** The one derivation from a Host semantic snapshot to a session surface
 * state. Pane chrome, terminal panes, Spaces rows and native search all read
 * it; none of them keeps a second copy of the snapshot's activity.
 *
 * Order matters: a process the Host reports gone is exited whatever attention
 * it last raised — stale approval on a dead session is not something a person
 * can answer. Its activity and attention then read as the agent state model
 * reads them (`hostActivityDisplayState`). A `starting` session shows its
 * activity, as it always did on these surfaces. */
export function sessionRuntimeDisplayState(
	runtime:
		| (Pick<
				HmuxAgentRuntimeState,
				| "lifecycle"
				| "activity"
				| "attention"
				| "startupGate"
				| "backgroundWork"
		  > &
				Partial<Pick<HmuxAgentRuntimeState, "turnFailure">>)
		| undefined,
): SessionRuntimeDisplayState | undefined {
	if (!runtime) return undefined;
	if (runtime.lifecycle === "exited") return "exited";
	return hostActivityDisplayState(runtime);
}
