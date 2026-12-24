import { boundedNonEmptyString, isRecord } from "@/lib/payloadGuards";

/** The typed part of a source-window refusal. A refusal keeps its code across
 * the bridge, so the requesting surface decides from it exactly as the source
 * pane's own surface does, and the backend's typed reason as the backend sent
 * it (`details.reasonCode`), such as why a stop kept the source, with the
 * check of an account's folder that a refused login failed beside it
 * (`reasonCheck`, #2662), or the one a change the backend already admitted
 * waits on (`pendingCheck`).
 * `submitted: false` says the refused step started nothing. */
interface RefusalDetails {
	reasonCode?: string;
	reasonCheck?: string;
	pendingCheck?: string;
}

export interface AgentSessionWindowCommandRefusal {
	code?: string;
	details?: RefusalDetails;
	submitted?: false;
}

/** A refusal as the requesting window rejects with it. */
export class AgentSessionWindowCommandError extends Error {
	readonly code?: string;
	readonly details?: RefusalDetails;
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
	const typed = {
		...(isRecord(details) && boundedNonEmptyString(details.reasonCode, 256)
			? { reasonCode: details.reasonCode }
			: {}),
		...(isRecord(details) && boundedNonEmptyString(details.reasonCheck, 256)
			? { reasonCheck: details.reasonCheck }
			: {}),
		...(isRecord(details) && boundedNonEmptyString(details.pendingCheck, 256)
			? { pendingCheck: details.pendingCheck }
			: {}),
	};
	return {
		...(boundedNonEmptyString(code, 256) ? { code } : {}),
		...(Object.keys(typed).length ? { details: typed } : {}),
		...(submitted === false ? { submitted } : {}),
	};
}
