/** Reads a failed turn's provider cause from the rows the backend records
 * with that turn's failure; turnFailureReason words it. */

import type {
	AgentTimelineItemBodyV1,
	AgentTimelineRowV1,
} from "@/lib/agents/chat/agentConversationTypes";
import { saidUnconfirmedOfDeleted } from "@/lib/agents/chat/deletedMessage";
import {
	type AgentTimelineFailureV1,
	type FailedTurnLogin,
	parseTurnFailureReason,
	turnErrorDetail,
	type TurnFailureCause,
	type TurnFailureReason,
} from "@/lib/agents/chat/turnFailureReason";
import {
	DELIVERY_UNCONFIRMED_WORDS,
	isDeliveryUnconfirmedRow,
} from "@/lib/agents/chat/unconfirmedDelivery";

/** dure_app::AGENT_TURN_FAILURE_CAUSE_EVIDENCE_KIND_V1 */
export const TURN_FAILURE_CAUSE_EVIDENCE_KIND = "turn_failure_cause";
/** dure_app::AGENT_PROVIDER_ERROR_CODE_V1 */
const PROVIDER_ERROR_CODE = "provider_assistant_error";
/** The codes an error row carries for a failure's own words: Claude's, the
 * failure's reason where the provider's bridge knew it, or Codex's where it
 * did not. */
const isFailureWordsCode = (code: string): boolean =>
	code === PROVIDER_ERROR_CODE ||
	code === "codex_app_server_error" ||
	parseTurnFailureReason(code) !== undefined;

/** What a failed turn's cause is read from in a timeline row: the prompt the
 * row belongs to and its body. The phone's chat reads its rows as these. */
export interface TurnFailureCauseRow {
	readonly item: {
		readonly clientMessageId: string | null;
		readonly body: AgentTimelineItemBodyV1;
	};
}

/** Whether `row` is part of the cause of the failed turn that sent
 * `clientMessageId`, shown with that failure rather than as a row of its own. */
export function isTurnFailureCauseRow(
	row: TurnFailureCauseRow,
	clientMessageId: string | null,
): boolean {
	const body = row.item.body;
	if (clientMessageId === null || row.item.clientMessageId !== clientMessageId) return false;
	if (body.type === "provider_evidence") return body.kind === TURN_FAILURE_CAUSE_EVIDENCE_KIND;
	// Keep a newer backend's cloud detail with the failure even if we
	// don't have a translation for its code yet.
	return body.type === "error" && (isFailureWordsCode(body.code) || body.code.startsWith("cloud_"));
}

/** Whether `row` is Dure's word that nobody knows whether the agent has the
 * message `clientMessageId`, also as the backend gives that row once the
 * message was deleted (#5097). A cloud's agent says it in its own words,
 * which send the person to that cloud: those stand on their own. */
export function saysTurnUnconfirmed(
	row: TurnFailureCauseRow,
	clientMessageId: string | null,
): boolean {
	const { body } = row.item;
	if (row.item.clientMessageId !== clientMessageId) return false;
	return (
		saidUnconfirmedOfDeleted(body) ||
		(isDeliveryUnconfirmedRow(row) &&
			body.type === "error" &&
			body.message === DELIVERY_UNCONFIRMED_WORDS)
	);
}

/** The provider's cause of the failed turn that sent `clientMessageId`, from
 * the cause rows the backend records before that turn's failure. Without one,
 * whether anybody knows that the agent has the message: this decides it for
 * every place that words a failed turn (#4817). */
export function turnFailureCause(
	rows: readonly TurnFailureCauseRow[],
	clientMessageId: string | null,
): TurnFailureCause | undefined {
	let cause: TurnFailureCause | undefined;
	for (const row of rows) {
		if (!isTurnFailureCauseRow(row, clientMessageId)) continue;
		const body = row.item.body;
		cause ??= {
			error: null,
			status: null,
			words: null,
			requiredRuntimeVersion: null,
		};
		if (body.type === "error") {
			cause = { ...cause, words: turnErrorDetail(body) };
		} else if (body.type === "provider_evidence") {
			const value = body.value as {
				error?: unknown;
				status?: unknown;
				requiredRuntimeVersion?: unknown;
			} | null;
			cause = {
				...cause,
				error: typeof value?.error === "string" ? value.error : null,
				status: Number.isSafeInteger(value?.status)
					? (value?.status as number)
					: null,
				requiredRuntimeVersion:
					typeof value?.requiredRuntimeVersion === "string"
						? value.requiredRuntimeVersion
						: null,
			};
		}
	}
	return (
		cause ??
		(rows.some((row) => saysTurnUnconfirmed(row, clientMessageId))
			? {
					error: null,
					status: null,
					words: null,
					requiredRuntimeVersion: null,
					unconfirmed: true,
				}
			: undefined)
	);
}

export interface LatestTurnFailure {
	readonly reason: TurnFailureReason;
	/** What the provider said, when the loaded rows hold the failed turn's
	 * cause. */
	readonly cause?: TurnFailureCause;
	/** Identity of the failed lifecycle row, so a dismissal is scoped to it. */
	readonly itemId: string;
	/** Provider timestamp of the failure; stable across history replay into a
	 * new session, which is what a once-per-episode fence must key on. */
	readonly createdAtMs: number;
	/** The login it ran on, where its backend says so. */
	readonly login?: FailedTurnLogin;
}

/** The authoritative failure, with its provider cause when `rows` (the
 * loaded page) hold the failed turn's cause rows. */
export function latestTurnFailure(
	failure: AgentTimelineFailureV1 | null | undefined,
	rows: readonly AgentTimelineRowV1[] = [],
): LatestTurnFailure | undefined {
	if (!failure) return undefined;
	const failed = rows.find((row) => row.item.itemId === failure.itemId);
	const cause = failed && turnFailureCause(rows, failed.item.clientMessageId);
	return {
		reason: failure.reason,
		...(cause ? { cause } : {}),
		itemId: failure.itemId,
		createdAtMs: failure.createdAtMs,
		...(failure.login ? { login: failure.login } : {}),
	};
}

/** `failure` with its login under the ID the choices of `provider` list it
 * by: a backend can know one login by several IDs. */
export function withChosenLogin(
	failure: LatestTurnFailure | undefined,
	provider: string,
	choiceOf: (id: string) => { readonly id: string } | undefined,
): LatestTurnFailure | undefined {
	if (!failure?.login?.credentialId || failure.login.provider !== provider) return failure;
	const { credentialId } = failure.login;
	return {
		...failure,
		login: { provider, credentialId: choiceOf(credentialId)?.id ?? credentialId },
	};
}
