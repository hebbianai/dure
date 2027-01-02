/** Reads what Dure asked a cloud agent to do with its changes, and where they
 * are, which the backend keeps in the turn as evidence (dure-app
 * `AgentCloudPushRequestV1`, `AgentCloudResultV1`,
 * `AgentCloudChangesWaitingV1`). */

import type {
	AgentTimelineItemBodyV1,
	AgentTimelineRowV1,
} from "@/lib/agents/chat/agentConversationTypes";
import { sentences, t } from "@/lib/i18n";
import { shortCommitIds } from "@/lib/scm/commitIds";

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
	/** Dure asked for a push because the person allowed it for the repository. */
	readonly allowed: boolean;
	readonly copy: (typeof PUSH_COPY)[keyof typeof PUSH_COPY] | typeof PUSH_ALLOWED_COPY;
}

/** dure_app::AgentCloudRepositoryV1 */
export type CloudRepositorySeenBy = keyof typeof PUSH_COPY;

/** Who sees a push there. Any other word reads as one nobody could tell. */
const repositoryOf = (value: unknown): CloudRepositorySeenBy =>
	Object.keys(PUSH_COPY).find((known): known is CloudRepositorySeenBy => known === value) ??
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
	readonly seenBy: CloudRepositorySeenBy;
	/** Asks whether to bring them here, and says who would see the branch. */
	readonly copy: (typeof WAITING_COPY)[keyof typeof WAITING_COPY];
}

export function readCloudChangesWaiting(
	body: AgentTimelineItemBodyV1,
): CloudChangesWaiting | undefined {
	const value = branchEvidence(body, CLOUD_CHANGES_WAITING_EVIDENCE_KIND);
	if (!value) return undefined;
	const seenBy = repositoryOf(value.repository);
	return {
		branch: value.branch,
		...(typeof value.name === "string" && value.name ? { repository: value.name } : {}),
		seenBy,
		copy: WAITING_COPY[seenBy],
	};
}

export interface CloudResult {
	readonly branch: string;
	/** Whether the project's branch holds the changes. */
	readonly here: boolean;
	readonly copy: (typeof COPY)[CloudResultState];
	readonly warning?: string;
}

const ADDRESS_AUDIENCE = {
	public: "agents.chat.cloudAddress.public",
	internal: "agents.chat.cloudAddress.internal",
	unknown: "agents.chat.cloudAddress.unknown",
} as const;

/** The warning's sentences, in the catalog of the client showing the branch. */
export function addressWarning(value: unknown, translate: typeof t): string[] | undefined {
	if (!value || typeof value !== "object") return;
	const { repository, count, commits } = value as Record<string, unknown>;
	const audience = repositoryOf(repository);
	if (
		audience === "private" ||
		typeof count !== "number" || !Number.isSafeInteger(count) ||
		!Array.isArray(commits) || !commits.length || commits.length > Math.min(count, 20) ||
		!commits.every((id) => typeof id === "string" && /^(?:[0-9a-f]{40}|[0-9a-f]{64})$/i.test(id))
	) return;
	// Three show which commits it is about. The agent that started the task has them all.
	const ids = shortCommitIds(commits, count);
	return [
		translate(count === 1 ? "agents.chat.cloudAddress.one" : "agents.chat.cloudAddress.many", { count, ids }),
		translate(ADDRESS_AUDIENCE[audience]),
		translate("agents.chat.cloudAddress.recovery"),
	];
}

/** The result `body` holds; undefined for any other body, and for a state
 * that a newer backend knows and this app doesn't. */
export function readCloudResult(body: AgentTimelineItemBodyV1): CloudResult | undefined {
	const value = branchEvidence(body, CLOUD_RESULT_EVIDENCE_KIND);
	if (!value || !isState(value.state)) return undefined;
	const warning = addressWarning(value.addressWarning, t);
	return {
		branch: value.branch,
		here: value.state === "here",
		copy: COPY[value.state],
		warning: warning && sentences(warning),
	};
}

/** Whether `body` says where a turn's changes are, which stands below it. */
export const isCloudChangesRow = (body: AgentTimelineItemBodyV1): boolean =>
	(readCloudResult(body) ?? readCloudChangesWaiting(body)) !== undefined;

/** The line the agent was asked to end with (dure-app `codex_cloud/result.rs`),
 * as the backend reads it. */
const UNPUSHED_LINE = /(?:^|\n)[ \t*`_-]*Changes not pushed\.[ \t*`_-]*\s*$/;

/** An answer without the line that says its changes were not pushed. */
export const withoutUnpushed = (markdown: string): string => markdown.replace(UNPUSHED_LINE, "");

/** The rows as Chat shows them: where a turn's changes wait in the cloud, its
 * answer leaves out the line that says so, since Dure's own stands below it. */
export function withoutUnpushedLine(
	rows: readonly AgentTimelineRowV1[],
): readonly AgentTimelineRowV1[] {
	let shown: AgentTimelineRowV1[] | undefined;
	for (const [at, { item }] of rows.entries()) {
		if (!readCloudChangesWaiting(item.body)) continue;
		let answer = at - 1;
		while (answer >= 0 && rows[answer].item.body.type !== "message") answer--;
		const row = rows[answer];
		if (row?.item.body.type !== "message" || row.item.body.role !== "assistant") continue;
		const markdown = withoutUnpushed(row.item.body.markdown);
		if (markdown === row.item.body.markdown) continue;
		shown ??= [...rows];
		shown[answer] = { ...row, item: { ...row.item, body: { ...row.item.body, markdown } } };
	}
	// An answer of that line alone goes.
	return (
		shown?.filter(
			({ item: { body } }, at) =>
				body === rows[at].item.body || body.type !== "message" || body.markdown,
		) ?? rows
	);
}
