// Where a person put an agent among the agents that manage others: under one
// Agent, or at the top level. Its backend owns it, like a recorded Run parent
// (agentManagerLink.ts); the Agent record keeps a copy, read by the one
// relation owner (agentRelationFacts.ts), where it wins over every recorded
// fact. Nothing here is inferred: the
// person names both sides. The Agent type names it, so the module imports no
// store, i18n, React or relation forest (agentManagerOptions.ts reads that).
import { parseAgentRunParentAgentV1 } from "@/lib/agents/agentRunParent";
import { asRecord, hasOnlyKeys } from "@/lib/payloadGuards";

/** Under the Agent `agentId`, or at the top level. */
export type AgentManagerChoiceV1 =
	| { readonly agentId: string }
	| { readonly topLevel: true };

/** The persisted choice. Anything malformed is dropped, which only leaves the
 * Agent to its recorded facts; it never invalidates the Agent record. */
export function parseAgentManagerChoiceV1(
	value: unknown,
): AgentManagerChoiceV1 | undefined {
	const agent = parseAgentRunParentAgentV1(value);
	if (agent) return agent;
	const candidate = asRecord(value);
	return candidate &&
		hasOnlyKeys(candidate, ["topLevel"]) &&
		candidate.topLevel === true
		? { topLevel: true }
		: undefined;
}
