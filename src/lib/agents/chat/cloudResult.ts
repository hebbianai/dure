/** Reads what Dure asked a cloud agent to do with its changes, and where they
 * are, which the backend keeps in the turn as evidence (dure-app
 * `AgentCloudPushRequestV1`, `AgentCloudResultV1`,
 * `AgentCloudChangesWaitingV1`). */

import type { AgentTimelineItemBodyV1 } from "@/lib/agents/chat/agentConversationTypes";

/** dure_app::AGENT_CLOUD_RESULT_EVIDENCE_KIND_V1 */
const CLOUD_RESULT_EVIDENCE_KIND = "cloud_result";

/** dure_app::AGENT_CLOUD_CHANGES_WAITING_EVIDENCE_KIND_V1 */
const CLOUD_CHANGES_WAITING_EVIDENCE_KIND = "cloud_changes_waiting";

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

const PUSH_COPY = {
	private: "agents.chat.cloudPush.private",
	internal: "agents.chat.cloudPush.internal",
	public: "agents.chat.cloudPush.public",
	unknown: "agents.chat.cloudPush.unknown",
} as const;

const PUSH_ALLOWED_COPY = "agents.chat.cloudPush.allowed";

export interface CloudPushRequest {
	readonly branch: string;
	/** Dure asked for a push because the person allowed it for the project. */
	readonly allowed: boolean;
	readonly copy: (typeof PUSH_COPY)[keyof typeof PUSH_COPY] | typeof PUSH_ALLOWED_COPY;
}

/** Who sees a push there. Any other word reads as one nobody could tell. */
const repositoryOf = (value: unknown): keyof typeof PUSH_COPY =>
	Object.keys(PUSH_COPY).find((known): known is keyof typeof PUSH_COPY => known === value) ??
	"unknown";

/** What Dure added to the message that opened this turn; undefined for any
 * other body. */
export function readCloudPushRequest(
	body: AgentTimelineItemBodyV1,
): CloudPushRequest | undefined {
	const value = branchEvidence(body, CLOUD_PUSH_REQUEST_EVIDENCE_KIND);
	if (!value) return undefined;
	const allowed = value.allowed === true;
	return {
		branch: value.branch,
		allowed,
		copy: allowed ? PUSH_ALLOWED_COPY : PUSH_COPY[repositoryOf(value.repository)],
	};
}

const WAITING_COPY = {
	private: "agents.chat.cloudQuestion.private",
	internal: "agents.chat.cloudQuestion.internal",
	public: "agents.chat.cloudQuestion.public",
	unknown: "agents.chat.cloudQuestion.unknown",
} as const;

/** Changes that a cloud agent's turn left in the cloud. */
export interface CloudChangesWaiting {
	readonly branch: string;
	/** `owner/name` on GitHub, which a lasting yes is given for. */
	readonly repository?: string;
	/** Asks whether to bring them here, and says who would see the branch. */
	readonly copy: (typeof WAITING_COPY)[keyof typeof WAITING_COPY];
}

export function readCloudChangesWaiting(
	body: AgentTimelineItemBodyV1,
): CloudChangesWaiting | undefined {
	const value = branchEvidence(body, CLOUD_CHANGES_WAITING_EVIDENCE_KIND);
	if (!value) return undefined;
	return {
		branch: value.branch,
		...(typeof value.name === "string" && value.name ? { repository: value.name } : {}),
		copy: WAITING_COPY[repositoryOf(value.repository)],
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
