import type {
	AgentUpdateCandidate,
	AgentUpdateRowState,
} from "@/lib/agents/agentUpdate";
import { agentUpdateBackend } from "@/lib/agents/agentUpdateBackend";
import { addAgentUpdate } from "@/lib/agents/agentUpdateRun";
import { agentUpdatePaneText } from "@/lib/agents/agentUpdateText";
import { rehostManagedBuild } from "@/lib/sessions/managed/managedBuildRehostWorkflow";
import type { RemoteHmuxManagedPaneBindingV1 } from "@/lib/terminal/terminalBinding";
import {
	beginPaneActionProgress,
	paneActionPending,
} from "@/lib/workspace/pane/paneActionRegistry";

/** Replaces the runtime a pane presents, one replacement per pane at a
 * time: the pane shows it in progress until it settles, whichever control
 * asked for it. */
export async function runPaneRehost<Result>(
	paneId: string,
	replace: () => Promise<Result>,
): Promise<Result> {
	if (paneActionPending(paneId, "rehost")) {
		throw new Error("Hmux pane rehost action is already running");
	}
	const finishProgress = beginPaneActionProgress(paneId, "rehost");
	try {
		return await replace();
	} finally {
		finishProgress();
	}
}

/** Rehosts the managed runtime a pane presents on the current Hmux build,
 * carrying its conversation over: the pane menu's Rehost on current build,
 * which an Agent's composer also offers while its Host predates what the
 * person asked for. */
export async function rehostPaneOnCurrentBuild(
	source: string | RemoteHmuxManagedPaneBindingV1,
	paneId: string,
): Promise<void> {
	await runPaneRehost(paneId, () => rehostManagedBuild(source, paneId));
}

/** The update a pane asked for did not happen: `message` says why in the
 * list's words, and `state` is what the agent was found in. */
export class PaneAgentUpdateError extends Error {
	constructor(
		readonly state: AgentUpdateRowState,
		message: string,
	) {
		super(message);
		this.name = "PaneAgentUpdateError";
	}
}

/** A local agent's "Update to <release>": the same guarded restart Update
 * agents sends, for this one agent, now. The backend refuses an agent that
 * is not resting and says why; one refused for now goes to the Update agents
 * run, which asks again once it rests. The pane shows the restart in
 * progress until the request settles. Throws `PaneAgentUpdateError` unless
 * it updated. */
export async function updatePaneAgent(
	candidate: AgentUpdateCandidate,
	paneId: string,
): Promise<void> {
	// As in a run: an error before the restart request asked nothing of it.
	const state = await runPaneRehost(paneId, () =>
		agentUpdateBackend.update(candidate).catch(
			(error: unknown): AgentUpdateRowState => ({
				kind: "refused",
				message: error instanceof Error ? error.message : String(error),
			}),
		),
	);
	if (state.kind === "waiting") {
		addAgentUpdate(candidate, state, agentUpdateBackend);
	}
	const message = agentUpdatePaneText(state, {
		from: candidate.fromVersion,
		to: candidate.toVersion,
	});
	if (message !== null) throw new PaneAgentUpdateError(state, message);
}
