import { boundedNonEmptyString, isRecord } from "@/lib/payloadGuards";

/** The typed part of a source-window refusal. A refusal keeps its code across
 * the bridge, so the requesting surface decides from it exactly as the source
 * pane's own surface does. `reasonCode` is the backend's typed reason, such as
 * why a stop kept the source (#2662). `submitted: false` says the refused step
 * started nothing. */
export interface AgentSessionWindowCommandRefusal {
	code?: string;
	reasonCode?: string;
	submitted?: false;
}

/** A refusal as the requesting window rejects with it. */
export class AgentSessionWindowCommandError extends Error {
	readonly code?: string;
	readonly reasonCode?: string;
	readonly submitted?: false;
	constructor(message: string, refusal: AgentSessionWindowCommandRefusal) {
		super(message);
		if (refusal.code !== undefined) this.code = refusal.code;
		if (refusal.reasonCode !== undefined) this.reasonCode = refusal.reasonCode;
		if (refusal.submitted === false) this.submitted = false;
	}
}

/** The typed part of `value`: a source window's error, whose backend reason
 * sits under `details`, or a refusal that crossed, which carries it at the
 * top level. */
export function agentSessionWindowCommandRefusal(
	value: unknown,
): AgentSessionWindowCommandRefusal {
	if (!isRecord(value)) return {};
	const { code, submitted, details } = value;
	const reasonCode =
		value.reasonCode ?? (isRecord(details) ? details.reasonCode : undefined);
	return {
		...(boundedNonEmptyString(code, 256) ? { code } : {}),
		...(boundedNonEmptyString(reasonCode, 256) ? { reasonCode } : {}),
		...(submitted === false ? { submitted } : {}),
	};
}
