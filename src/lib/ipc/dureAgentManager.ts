// Each Agent's manager link as its backend owns it (#1288): the parent its
// Run recorded, and where a person put it (Move under, `dure runs parent`).
// The backend refuses the agent itself, a manager below it and a manager on
// another backend; which managers a person is offered (the same project) is
// the client's rule. It announces each choice to every client, so a choice
// made while the app was closed, or from the CLI while it is open, reaches the
// Work view.
import { parseAgentRunParentV1 } from "@/lib/agents/agentRunParent";
import {
	type AgentManagerChoiceV1,
	parseAgentManagerChoiceV1,
} from "@/lib/agents/relations/agentManagerChoice";
import type { AgentManagerLinkV1 } from "@/lib/agents/relations/agentManagerLink";
import { t } from "@/lib/i18n";
import {
	type DureAgentChangeEventV1,
	subscribeDureAgentChanges,
} from "@/lib/ipc/dureAgentChanges";
import { readAgentRunParents } from "@/lib/ipc/dureAgentRunParents";
import {
	createDureBackendRequester,
	type DureBackendInvoke,
	DureBackendRequestError,
	dureBackendCapabilityMissing,
} from "@/lib/ipc/dureBackend";
import type {
	DureBackendFeedOptionsV1,
	DureBackendFeedSubscriptionV1,
} from "@/lib/ipc/dureBackendFeed";
import { asRecord, hasOnlyKeys } from "@/lib/payloadGuards";

const CAPABILITY = "agent_manager.v1";
/** The most Agents one request names; the backend refuses more. */
export const AGENT_MANAGER_BATCH = 128;

/** The backend predates manager links: it records no choice, and moving an
 * agent there needs an update. */
export function agentManagerUnsupported(error: unknown): boolean {
	return dureBackendCapabilityMissing(error, CAPABILITY);
}

/** One answer: each Agent's facts keyed by Agent id, and the Agents whose
 * facts the backend could not read now. An Agent in neither has none.
 * `choices` is false for a backend that predates manager links, which
 * reports only Run parents. */
export interface AgentManagerLinksReadV1 {
	readonly links: ReadonlyMap<string, AgentManagerLinkV1>;
	readonly unread: ReadonlySet<string>;
	readonly choices: boolean;
}

function requester(profileId: string, invokeCommand?: DureBackendInvoke) {
	return createDureBackendRequester({
		profileId,
		invokeCommand,
		invalidResponseCode: "agent_manager_response_invalid",
		invalidResponseMessage: "ipc.dureRun.invalidResponse",
		backendChangedCode: "agent_manager_backend_changed",
		backendChangedMessage: "ipc.dureBackend.generationChanged",
		requestFailedCode: "agent_manager_transport_failed",
		requestFailedMessage: "ipc.dureRun.requestFailed",
	});
}

function invalidResponse(): DureBackendRequestError {
	return new DureBackendRequestError(
		"agent_manager_response_invalid",
		t("ipc.dureRun.invalidResponse"),
		{ kind: "contract" },
	);
}

/** Each of these Agents' manager facts, as this backend reads them now. A
 * backend that predates manager links answers with its Run parents. */
export async function readAgentManagerLinks(
	profileId: string,
	agentIds: readonly string[],
	invokeCommand?: DureBackendInvoke,
): Promise<AgentManagerLinksReadV1> {
	let result: unknown;
	try {
		result = (
			await requester(profileId, invokeCommand)(
				"agent_manager.links",
				{ schemaVersion: 1, agentIds: [...agentIds] },
				{ kind: "complete_selected_snapshot" },
			)
		).result;
	} catch (error) {
		if (!agentManagerUnsupported(error)) throw error;
		const read = await readAgentRunParents(profileId, agentIds, invokeCommand);
		return {
			links: new Map(
				[...read.parents].map(([agentId, runParent]) => [
					agentId,
					{ runParent },
				]),
			),
			unread: read.unread,
			choices: false,
		};
	}
	const read = parseLinks(result, new Set(agentIds));
	if (!read) throw invalidResponse();
	return read;
}

/** Exactly one answer per requested Agent at most, each with a fact; anything
 * else is not this read's answer. */
function parseLinks(
	value: unknown,
	requested: ReadonlySet<string>,
): AgentManagerLinksReadV1 | undefined {
	const result = asRecord(value);
	if (
		result?.schemaVersion !== 1 ||
		!Array.isArray(result.links) ||
		!Array.isArray(result.unread)
	) {
		return undefined;
	}
	const links = new Map<string, AgentManagerLinkV1>();
	for (const entry of result.links) {
		const item = asRecord(entry);
		const agentId = item?.agentId;
		if (
			!item ||
			!hasOnlyKeys(item, ["agentId", "runParent", "managerChoice"]) ||
			typeof agentId !== "string" ||
			!requested.has(agentId) ||
			links.has(agentId)
		) {
			return undefined;
		}
		const runParent =
			item.runParent === undefined
				? undefined
				: parseAgentRunParentV1(item.runParent);
		const managerChoice =
			item.managerChoice === undefined
				? undefined
				: parseAgentManagerChoiceV1(item.managerChoice);
		if (
			(item.runParent !== undefined && !runParent) ||
			(item.managerChoice !== undefined && !managerChoice) ||
			(!runParent && !managerChoice)
		) {
			return undefined;
		}
		links.set(agentId, {
			...(runParent ? { runParent } : {}),
			...(managerChoice ? { managerChoice } : {}),
		});
	}
	const unread = new Set<string>();
	for (const agentId of result.unread) {
		if (
			typeof agentId !== "string" ||
			!requested.has(agentId) ||
			links.has(agentId) ||
			unread.has(agentId)
		) {
			return undefined;
		}
		unread.add(agentId);
	}
	return { links, unread, choices: true };
}

/** Records where a person put these Agents, all on this backend, in one
 * change. Resolves once the backend confirmed every one of them; a refused
 * choice rejects with the backend's code and changes nothing. */
export async function chooseAgentManager(
	profileId: string,
	agentIds: readonly string[],
	managerChoice: AgentManagerChoiceV1,
	invokeCommand?: DureBackendInvoke,
): Promise<void> {
	const { result } = await requester(profileId, invokeCommand)(
		"agent_manager.choose",
		{ schemaVersion: 1, agentIds: [...agentIds], managerChoice },
	);
	const receipt = asRecord(result);
	const agents = receipt?.agents;
	if (
		receipt?.schemaVersion !== 1 ||
		JSON.stringify(receipt.managerChoice) !== JSON.stringify(managerChoice) ||
		!Array.isArray(agents) ||
		agents.length !== agentIds.length ||
		!agents.every((entry, index) => {
			const item = asRecord(entry);
			return (
				item?.agentId === agentIds[index] && typeof item.changed === "boolean"
			);
		})
	) {
		throw invalidResponse();
	}
}

/** The backend subscription that names each Agent whose manager choice
 * another client changed, such as `dure runs parent`. */
const AGENT_MANAGER_CHANGES = {
	operation: "agent_manager.changes.subscribe",
	capability: CAPABILITY,
	topic: "agent_manager.changes",
	subscriptionPrefix: "agent-manager-changes",
	invalidResponseCode: "agent_manager_changes_response_invalid",
	invalidResponseMessage: "ipc.dureRun.invalidResponse",
	requestFailedCode: "agent_manager_changes_transport_failed",
	requestFailedMessage: "ipc.dureRun.requestFailed",
} as const;

/** Subscribe to the manager choice changes of one backend profile. Resolves
 * to `null` when that backend predates manager links. */
export function subscribeDureAgentManagerChanges(
	profileId: string,
	onEvent: (event: DureAgentChangeEventV1) => void,
	options?: DureBackendFeedOptionsV1,
): Promise<DureBackendFeedSubscriptionV1 | null> {
	return subscribeDureAgentChanges(
		AGENT_MANAGER_CHANGES,
		profileId,
		onEvent,
		options,
	);
}
