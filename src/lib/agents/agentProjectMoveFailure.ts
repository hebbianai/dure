import { ownLoginCause } from "@/lib/agents/ownLoginCause";
import { t } from "@/lib/i18n";
import { isSourceBusyRefusal } from "../../../cli/lib/contracts/agent-busy-reasons.mjs";

/** What a failed move step says, and whether the dialog starts over with a
 * fresh preparation because the refusal changed nothing. */
export interface AgentProjectMoveFailure {
	readonly message: string;
	readonly startOver: boolean;
}

/** Refusals that changed nothing: the plan they refused is spent. */
const START_OVER: readonly string[] = [
	"agent_project_move_preview_stale",
	"agent_runtime_source_busy",
	"agent_runtime_source_retained",
];

/** A move step's error, from the backend or across the window bridge, which
 * keeps the backend's `details.reasonCode`: a busy session says so, before
 * admission or kept by the stop, and a move refused for the agent's own
 * login names why, whether the check before it or the stop found it (#2662). */
export function agentProjectMoveFailure(
	cause: unknown,
): AgentProjectMoveFailure {
	const fields =
		cause && typeof cause === "object"
			? (cause as {
					code?: unknown;
					submitted?: unknown;
					details?: { reasonCode?: unknown };
				})
			: {};
	const code = typeof fields.code === "string" ? fields.code : "";
	const reasonCode = fields.details?.reasonCode;
	const startOver = START_OVER.includes(code) || fields.submitted === false;
	if (code.startsWith("agent_project_move_provider_version_")) {
		return { message: t("agents.projectMove.versionRequired"), startOver };
	}
	if (isSourceBusyRefusal(code, reasonCode)) {
		return { message: t("agents.projectMove.sourceBusy"), startOver };
	}
	// The conversation may be stopped, so the move says only that it didn't
	// happen, not that the agent keeps running.
	const login = ownLoginCause(code, reasonCode);
	return {
		message: login
			? t("agents.projectMove.loginRefused", { reason: login })
			: t("agents.projectMove.failed"),
		startOver,
	};
}
