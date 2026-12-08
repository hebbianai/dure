type ParticipantRef = string;

interface InteractionAuthorityProjection {
	workspaceId: string;
	tenantRef?: string;
}

export interface InteractionTargetProjection {
	authority: InteractionAuthorityProjection;
	runId: string;
	taskId: string;
	dispatchId: string;
	generation: number;
}

export interface InteractionAudienceGrant {
	membershipRef: string;
	participant: ParticipantRef;
	roles: string[];
}

interface InteractionCommonProjection {
	id: string;
	target: InteractionTargetProjection;
	revision: number;
	title: string;
	descriptionMarkdown: string;
	author: ParticipantRef;
	audience: { grants: InteractionAudienceGrant[] };
	createdAtMs: number;
}

interface SelectOptionProjection {
	id: string;
	label: string;
	descriptionMarkdown?: string;
}

export type DecisionResponseProjection =
	| { kind: "text"; minBytes: number; maxBytes: number }
	| {
			kind: "select";
			options: SelectOptionProjection[];
			minSelections: number;
			maxSelections: number;
	  };

export type DecisionAnswerProjection =
	| { kind: "text"; value: string }
	| { kind: "select"; optionIds: string[] };

export type InteractionProjection =
	| {
			kind: "message";
			common: InteractionCommonProjection;
			purpose: "update" | "completion_report";
	  }
	| {
			kind: "decision";
			common: InteractionCommonProjection;
			response: DecisionResponseProjection;
			state: "open" | "answered";
			answer?: DecisionAnswerProjection;
	  };

const encoder = new TextEncoder();

/** Whether an answer is one the response accepts: a text answer within its
 * byte bounds (UTF-8, as the service counts), or a choice of the offered
 * options within the selection bounds. The one check for every form that
 * answers a Decision or a team question. */
export function answerFitsResponse(
	answer: DecisionAnswerProjection,
	response: DecisionResponseProjection,
): boolean {
	if (answer.kind === "text" && response.kind === "text") {
		const length = encoder.encode(answer.value).length;
		return length >= response.minBytes && length <= response.maxBytes;
	}
	if (answer.kind === "select" && response.kind === "select") {
		const optionIds = new Set(response.options.map((option) => option.id));
		return (
			answer.optionIds.length >= response.minSelections &&
			answer.optionIds.length <= response.maxSelections &&
			answer.optionIds.every((optionId) => optionIds.has(optionId))
		);
	}
	return false;
}
