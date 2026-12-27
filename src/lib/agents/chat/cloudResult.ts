/** Reads where the changes of a cloud agent's turn are, which the backend
 * keeps in that turn as evidence (dure-app `AgentCloudResultV1`). */

import type { AgentTimelineItemBodyV1 } from "@/lib/agents/chat/agentConversationTypes";

/** dure_app::AGENT_CLOUD_RESULT_EVIDENCE_KIND_V1 */
const CLOUD_RESULT_EVIDENCE_KIND = "cloud_result";

const COPY = {
	here: "agents.chat.cloudResult.here",
	not_fetched: "agents.chat.cloudResult.notFetched",
	different: "agents.chat.cloudResult.different",
	checked_out: "agents.chat.cloudResult.checkedOut",
	own_commits: "agents.chat.cloudResult.ownCommits",
} as const;

type CloudResultState = keyof typeof COPY;

const isState = (state: unknown): state is CloudResultState =>
	typeof state === "string" && Object.keys(COPY).includes(state);

export interface CloudResult {
	readonly branch: string;
	/** Whether the project's branch holds the changes. */
	readonly here: boolean;
	readonly copy: (typeof COPY)[CloudResultState];
}

/** The result `body` holds; undefined for any other body, and for a state
 * that a newer backend knows and this app doesn't. */
export function readCloudResult(body: AgentTimelineItemBodyV1): CloudResult | undefined {
	if (
		body.type !== "provider_evidence" ||
		body.namespace !== "dure" ||
		body.kind !== CLOUD_RESULT_EVIDENCE_KIND
	)
		return undefined;
	const value = body.value as { branch?: unknown; state?: unknown } | null;
	const { branch, state } = value ?? {};
	if (typeof branch !== "string" || !branch) return undefined;
	if (!isState(state)) return undefined;
	return { branch, here: state === "here", copy: COPY[state] };
}
