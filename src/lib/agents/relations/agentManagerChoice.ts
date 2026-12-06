// Where a person put an agent among the agents that manage others: under one
// Agent, at the top level, or back under the parent its Run recorded. Its
// backend owns it (agentManagerLink.ts); the Agent record keeps a copy, read
// by the one relation owner (agentRelationFacts.ts), where an Agent or the top
// level wins over every recorded fact and `runParent` leaves the Agent to
// them. Nothing here is inferred: the person names both sides. The Agent type
// names it, so the module imports no store, i18n, React or relation forest
// (agentManagerOptions.ts reads that).
import { parseAgentRunParentAgentV1 } from "@/lib/agents/agentRunParent";
import { asRecord, hasOnlyKeys } from "@/lib/payloadGuards";

/** Under the Agent `agentId`, at the top level, or under the Run parent. */
export type AgentManagerChoiceV1 =
	| { readonly agentId: string }
	| { readonly topLevel: true }
	| { readonly runParent: true };

/** Whether a choice overrides the Agent's recorded facts: it names an Agent
 * or the top level, rather than putting the Agent back under its Run
 * parent. */
export function overridesRunParent(
	choice: AgentManagerChoiceV1 | undefined,
): boolean {
	return choice !== undefined && !("runParent" in choice);
}

/** The persisted choice. Anything malformed is dropped, which only leaves the
 * Agent to its recorded facts; it never invalidates the Agent record. */
export function parseAgentManagerChoiceV1(
	value: unknown,
): AgentManagerChoiceV1 | undefined {
	const agent = parseAgentRunParentAgentV1(value);
	if (agent) return agent;
	const candidate = asRecord(value);
	if (!candidate) return undefined;
	if (hasOnlyKeys(candidate, ["topLevel"]) && candidate.topLevel === true) {
		return { topLevel: true };
	}
	return hasOnlyKeys(candidate, ["runParent"]) && candidate.runParent === true
		? { runParent: true }
		: undefined;
}
