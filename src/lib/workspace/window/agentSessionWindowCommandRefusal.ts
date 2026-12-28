import type { DureAgentRuntimeChangeProgress } from "@/lib/ipc/dureAgentRuntime";
import { moveBackgroundDetails } from "../../../../cli/lib/contracts/agent-project-move.mjs";
import { boundedNonEmptyString, isRecord } from "@/lib/payloadGuards";

/** The typed part of a source-window refusal. A refusal keeps its code across
 * the bridge, so the requesting surface decides from it exactly as the source
 * pane's own surface does, and the backend's typed reason as the backend sent
 * it (`details.reasonCode`), such as why a stop kept the source, with the
 * check of an account's folder that a refused login failed beside it
 * (`reasonCheck`, #2662), or the one a change the backend already admitted
 * waits on (`pendingCheck`), or the background session a move is refused for
 * (`backgroundSessionId`, in the account's `accountFolder`, for an agent
 * that works in `agentFolder`, #3893).
 * `submitted: false` says the refused step started nothing; `outcome` says
 * what the read after an error found of a change the backend admitted: still
 * driven, or not learnt in time. */
interface RefusalDetails {
	reasonCode?: string;
	reasonCheck?: string;
	alternative?: string;
	pendingCheck?: string;
	backgroundSessionId?: string;
	accountFolder?: string;
	agentFolder?: string;
}

const OUTCOMES: readonly unknown[] = [
	"under_way",
	"unconfirmed",
] satisfies readonly DureAgentRuntimeChangeProgress[];

export interface AgentSessionWindowCommandRefusal {
	code?: string;
	details?: RefusalDetails;
	submitted?: false;
	outcome?: DureAgentRuntimeChangeProgress;
}

/** A refusal as the requesting window rejects with it. */
export class AgentSessionWindowCommandError extends Error {
	readonly code?: string;
	readonly details?: RefusalDetails;
	readonly submitted?: false;
	readonly outcome?: DureAgentRuntimeChangeProgress;
	constructor(message: string, refusal: AgentSessionWindowCommandRefusal) {
		super(message);
		if (refusal.code !== undefined) this.code = refusal.code;
		if (refusal.details !== undefined) this.details = refusal.details;
		if (refusal.submitted === false) this.submitted = false;
		if (refusal.outcome !== undefined) this.outcome = refusal.outcome;
	}
}

/** The typed part of `value`, a source window's error or a refusal that
 * crossed: nothing else the sender put on it crosses. */
export function agentSessionWindowCommandRefusal(
	value: unknown,
): AgentSessionWindowCommandRefusal {
	if (!isRecord(value)) return {};
	const { code, submitted, details, outcome } = value;
	const alternative =
		(isRecord(details) && boundedNonEmptyString(details.alternative, 256)
			? details.alternative
			: undefined) ??
		(boundedNonEmptyString(value.alternative, 256)
			? value.alternative
			: undefined);
	const typed = {
		...(isRecord(details) && boundedNonEmptyString(details.reasonCode, 256)
			? { reasonCode: details.reasonCode }
			: {}),
		...(isRecord(details) && boundedNonEmptyString(details.reasonCheck, 256)
			? { reasonCheck: details.reasonCheck }
			: {}),
		...(alternative ? { alternative } : {}),
		// The login a kept source's reason is about, when not its own (#2662).
		...(isRecord(details) && boundedNonEmptyString(details.reasonLogin, 256)
			? { reasonLogin: details.reasonLogin }
			: {}),
		...(isRecord(details) && boundedNonEmptyString(details.pendingCheck, 256)
			? { pendingCheck: details.pendingCheck }
			: {}),
		...(isRecord(details) ? moveBackgroundDetails(details) : {}),
	};
	return {
		...(boundedNonEmptyString(code, 256) ? { code } : {}),
		...(Object.keys(typed).length ? { details: typed } : {}),
		...(submitted === false ? { submitted } : {}),
		...(OUTCOMES.includes(outcome)
			? { outcome: outcome as DureAgentRuntimeChangeProgress }
			: {}),
	};
}
