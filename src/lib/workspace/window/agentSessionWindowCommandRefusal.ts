import { boundedNonEmptyString, isRecord } from "@/lib/payloadGuards";

/** The typed part of a source-window refusal. A refusal keeps its code across
 * the bridge, so the requesting surface decides from it exactly as the source
 * pane's own surface does, and the backend's typed reason as the backend sent
 * it (`details.reasonCode`), such as why a stop kept the source (#2662).
 * `submitted: false` says the refused step started nothing. */
export interface AgentSessionWindowCommandRefusal {
	code?: string;
	details?: { reasonCode: string };
	submitted?: false;
}

/** A refusal as the requesting window rejects with it. */
export class AgentSessionWindowCommandError extends Error {
	readonly code?: string;
	readonly details?: { reasonCode: string };
	readonly submitted?: false;
	constructor(message: string, refusal: AgentSessionWindowCommandRefusal) {
		super(message);
		if (refusal.code !== undefined) this.code = refusal.code;
		if (refusal.details !== undefined) this.details = refusal.details;
		if (refusal.submitted === false) this.submitted = false;
	}
}

/** The typed part of `value`, a source window's error or a refusal that
 * crossed: nothing else the sender put on it crosses. */
export function agentSessionWindowCommandRefusal(
	value: unknown,
): AgentSessionWindowCommandRefusal {
	if (!isRecord(value)) return {};
	const { code, submitted, details } = value;
	const reasonCode = isRecord(details) ? details.reasonCode : undefined;
	return {
		...(boundedNonEmptyString(code, 256) ? { code } : {}),
		...(boundedNonEmptyString(reasonCode, 256)
			? { details: { reasonCode } }
			: {}),
		...(submitted === false ? { submitted } : {}),
	};
}
