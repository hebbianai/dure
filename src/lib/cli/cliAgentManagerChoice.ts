// `dure runs parent`: put existing agents under another agent of their
// project, or at the top level, as the Work view's row menu does. The CLI
// names every side by its exact Agent ID; the app checks the choice by the
// rule its menu offers candidates by (agentManagerOptions.ts) and records it
// through the one owner (agentManagerChoiceState.ts). Only where the app
// shows the agents changes: no Run record, delivery or runtime is touched.
import { setAgentManagerChoice } from "@/lib/agents/agentManagerChoiceState";
import {
	type AgentManagerChoiceV1,
	parseAgentManagerChoiceV1,
} from "@/lib/agents/relations/agentManagerChoice";
import {
	type AgentManagerChoiceRefusal,
	agentManagerChoiceRefusal,
} from "@/lib/agents/relations/agentManagerOptions";
import { agentRelationsOfState } from "@/lib/agents/relations/agentRelationFacts";
import { useStore } from "@/store";

const AGENT_MANAGER_CHOICE_ACTION = "agents.manager-choice";
const MAX_AGENTS = 256;
const MAX_AGENT_ID_LENGTH = 512;

const REFUSALS: Readonly<Record<AgentManagerChoiceRefusal, string>> = {
	agent_not_found: "An agent to move is no longer in the app's Agent list.",
	manager_not_found: "The manager is no longer in the app's Agent list.",
	manager_is_moving: "An agent can't be put under itself.",
	manager_other_project:
		"The manager works in another project. An agent goes only under another agent of its project.",
	manager_below:
		"The manager is below an agent being moved, which would close a loop. Move the manager out from under it first.",
};

class ManagerChoiceError extends Error {
	constructor(
		readonly code: string,
		message: string,
	) {
		super(message);
	}
}

interface ManagerChoiceRequest {
	readonly agentIds: readonly string[];
	readonly managerChoice: AgentManagerChoiceV1;
}

function parseRequest(params: Record<string, unknown>): ManagerChoiceRequest {
	const { agentIds } = params;
	const managerChoice = parseAgentManagerChoiceV1(params.managerChoice);
	if (
		params.schemaVersion !== 1 ||
		!managerChoice ||
		!Array.isArray(agentIds) ||
		agentIds.length === 0 ||
		agentIds.length > MAX_AGENTS ||
		!agentIds.every(
			(agentId) =>
				typeof agentId === "string" &&
				agentId.length > 0 &&
				agentId.length <= MAX_AGENT_ID_LENGTH,
		)
	) {
		throw new ManagerChoiceError(
			"invalid_request",
			"Exact agent IDs and a manager choice are required.",
		);
	}
	return { agentIds: [...new Set<string>(agentIds)], managerChoice };
}

interface ManagerChoiceDependencies {
	claim(reqId: string): Promise<boolean>;
	complete(reqId: string, result: unknown, action: string): Promise<unknown>;
	isMainWindow(): boolean;
	flush(): Promise<void>;
}

/** Records a person's manager choice for the CLI, and reports each agent's
 * display manager the relation owner reads afterwards. */
export async function dispatchCliAgentManagerChoice(
	request: { reqId: string; action: string; params: Record<string, unknown> },
	dependencies: ManagerChoiceDependencies,
): Promise<boolean> {
	if (request.action !== AGENT_MANAGER_CHOICE_ACTION) return false;
	if (
		!dependencies.isMainWindow() ||
		!(await dependencies.claim(request.reqId))
	)
		return true;
	let result: unknown;
	try {
		const { agentIds, managerChoice } = parseRequest(request.params);
		if (!useStore.persist.hasHydrated()) {
			throw new ManagerChoiceError(
				"client_not_ready",
				"The app's Agent list has not loaded yet.",
			);
		}
		const before = useStore.getState();
		const refusal = agentManagerChoiceRefusal(
			agentIds,
			managerChoice,
			before.agents,
			agentRelationsOfState(before),
		);
		if (refusal) throw new ManagerChoiceError(refusal, REFUSALS[refusal]);
		const earlier = new Map(
			before.agents.map((agent) => [
				agent.id,
				JSON.stringify(agent.managerChoice),
			]),
		);
		setAgentManagerChoice(agentIds, managerChoice);
		await dependencies.flush();
		const relations = agentRelationsOfState(useStore.getState());
		result = {
			ok: true,
			managerChoice: {
				schemaVersion: 1,
				managerChoice,
				agents: agentIds.map((agentId) => ({
					agentId,
					manager: relations.managerOf(agentId) ?? null,
					changed: earlier.get(agentId) !== JSON.stringify(managerChoice),
				})),
				persisted: true,
			},
		};
	} catch (error) {
		result = {
			ok: false,
			error: {
				code:
					error instanceof ManagerChoiceError
						? error.code
						: "agent_manager_choice_failed",
				message:
					error instanceof Error
						? error.message
						: "The manager choice failed; check where the app shows the agents before another change.",
			},
		};
	}
	await dependencies.complete(request.reqId, result, request.action);
	return true;
}
