/** Reads what Dure asked a cloud agent to do with its changes, and where they
 * are, which the backend keeps in the turn as evidence (dure-app
 * `AgentCloudPushRequestV1`, `AgentCloudResultV1`). */

import type { AgentTimelineItemBodyV1 } from "@/lib/agents/chat/agentConversationTypes";

/** dure_app::AGENT_CLOUD_RESULT_EVIDENCE_KIND_V1 */
const CLOUD_RESULT_EVIDENCE_KIND = "cloud_result";

/** dure_app::AGENT_CLOUD_PUSH_REQUEST_EVIDENCE_KIND_V1 */
const CLOUD_PUSH_REQUEST_EVIDENCE_KIND = "cloud_push_request";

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

/** The value of Dure's own evidence of `kind`, with the branch it names. */
function branchEvidence(
	body: AgentTimelineItemBodyV1,
	kind: string,
): { readonly branch: string; readonly [field: string]: unknown } | undefined {
	if (body.type !== "provider_evidence" || body.namespace !== "dure" || body.kind !== kind)
		return undefined;
	const value = body.value as { branch?: unknown; [field: string]: unknown } | null;
	const branch = value?.branch;
	return typeof branch === "string" && branch ? { ...value, branch } : undefined;
}

export interface CloudPushRequest {
	readonly branch: string;
	readonly copy: "agents.chat.cloudPush.byDefault" | "agents.chat.cloudPush.asTold";
}

/** What Dure added to the message that opened this turn; undefined for any
 * other body. */
export function readCloudPushRequest(
	body: AgentTimelineItemBodyV1,
): CloudPushRequest | undefined {
	const value = branchEvidence(body, CLOUD_PUSH_REQUEST_EVIDENCE_KIND);
	if (typeof value?.byDefault !== "boolean") return undefined;
	return {
		branch: value.branch,
		copy: value.byDefault ? "agents.chat.cloudPush.byDefault" : "agents.chat.cloudPush.asTold",
	};
}

export interface CloudResult {
	readonly branch: string;
	/** Whether the project's branch holds the changes. */
	readonly here: boolean;
	readonly copy: (typeof COPY)[CloudResultState];
}

/** The result `body` holds; undefined for any other body, and for a state
 * that a newer backend knows and this app doesn't. */
export function readCloudResult(body: AgentTimelineItemBodyV1): CloudResult | undefined {
	const value = branchEvidence(body, CLOUD_RESULT_EVIDENCE_KIND);
	if (!value || !isState(value.state)) return undefined;
	return { branch: value.branch, here: value.state === "here", copy: COPY[value.state] };
}
