import { resumeLoginRefusal } from "@/lib/agents/ownLoginCause";
import type { DureAgentActivityV1 } from "@/lib/ipc/dureAgentActivity";

export interface ChatLoginWait {
	readonly failure: string;
	readonly message: string;
}

/** Why a Chat's queued prompt waits behind its own failed login, from the
 * activity feed's capability-gated `reasonCode` (#3475). Known codes map to
 * the exact copy Resume's refusal uses (`ownLoginCause.ts`); unknown or
 * absent codes return `undefined` so the Chat keeps today's generic error and
 * never shows a raw code. */
export function chatLoginWait(
	activity:
		| Pick<
				DureAgentActivityV1,
				| "interactionSessionId"
				| "lifecycle"
				| "activity"
				| "attention"
				| "reasonCode"
		  >
		| undefined,
	interactionSessionId: string,
): ChatLoginWait | undefined {
	if (
		!activity ||
		activity.interactionSessionId !== interactionSessionId ||
		activity.lifecycle !== "running" ||
		activity.activity !== "waiting" ||
		activity.attention !== "error"
	) {
		return undefined;
	}
	return resumeLoginRefusal(activity.reasonCode);
}
