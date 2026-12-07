// `/agents/manager-choice`: where `dure runs parent` from a CLI older than
// the backend's `agent_manager.v1` posts a move (#949). Kept one release so a
// session pinned to such a CLI isn't told to update an app that is newer than
// it (#1288); remove it one release after 0.2.93, with the route and the
// `agents.manager_choice_v1` capability in src-tauri/src/server.rs. It
// forwards to the one write path (agentManagerChoiceState.ts), which the
// agents' backend checks and records, and answers in the receipt shape that
// CLI reads.
import { chooseAgentManagers } from "@/lib/agents/agentManagerChoiceState";
import { agentManagerMoveFailureText } from "@/lib/agents/agentManagerMoveReport";
import {
	type AgentManagerChoiceV1,
	parseAgentManagerChoiceV1,
} from "@/lib/agents/relations/agentManagerChoice";
import { agentRelationsOfState } from "@/lib/agents/relations/agentRelationFacts";
import { useStore } from "@/store";

const AGENT_MANAGER_CHOICE_ACTION = "agents.manager-choice";
const MAX_AGENTS = 256;
const MAX_AGENT_ID_LENGTH = 512;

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

/** Forwards an older CLI's manager choice, and reports each agent's display
 * manager the relation owner reads afterwards. */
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
		const earlier = new Map(
			useStore
				.getState()
				.agents.map((agent) => [agent.id, JSON.stringify(agent.managerChoice)]),
		);
		if (agentIds.some((agentId) => !earlier.has(agentId))) {
			throw new ManagerChoiceError(
				"agent_not_found",
				"An agent to move is no longer in the app's Agent list.",
			);
		}
		if ("agentId" in managerChoice && !earlier.has(managerChoice.agentId)) {
			throw new ManagerChoiceError(
				"manager_not_found",
				"The manager is no longer in the app's Agent list.",
			);
		}
		if (
			"agentId" in managerChoice &&
			agentIds.includes(managerChoice.agentId)
		) {
			throw new ManagerChoiceError(
				"manager_is_moving",
				"An agent can't be put under itself.",
			);
		}
		const [failure] = await chooseAgentManagers(agentIds, managerChoice);
		if (failure) {
			throw new ManagerChoiceError(
				failure.reason === "refused"
					? failure.code
					: "backend_capability_missing",
				agentManagerMoveFailureText(failure),
			);
		}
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
