import { ownLoginCause, underWayWords } from "@/lib/agents/ownLoginCause";
import { t } from "@/lib/i18n";
import {
	PROJECT_ACCOUNTS_MOVE_WIDENS_CODE,
	PROJECT_ACCOUNTS_NOT_ALLOWED_CODE,
} from "@/lib/ipc/dureProjectAccounts";
import { isSourceBusyRefusal } from "../../../cli/lib/contracts/agent-busy-reasons.mjs";
import {
	type AgentProjectMoveRefusal,
	agentProjectMoveRefusal,
	endsAgentProjectMovePlan,
	moveBackgroundCommands,
	moveBackgroundDetails,
} from "../../../cli/lib/contracts/agent-project-move.mjs";

/** A move the backend can't make, by the move contract's closed list, which
 * `dure runs move` words alike (#2662). */
const CANNOT_MOVE: Record<AgentProjectMoveRefusal, string> = {
	already_there: "agents.projectMove.alreadyThere",
	project_not_registered: "agents.projectMove.projectNotRegistered",
	history_unavailable: "agents.projectMove.historyUnavailable",
	kind_unsupported: "agents.projectMove.kindUnsupported",
	version_unsupported: "agents.projectMove.versionRequired",
	version_unchecked: "agents.projectMove.versionUnchecked",
	background_session: "agents.projectMove.backgroundSession",
	source_changing: "agents.projectMove.sourceChanging",
};
/** Trying again needs a fresh look at the source or the project list. Only
 * a refused preview starts over for it: a refused apply whose outcome no read
 * confirmed keeps its exact plan (#2662). */
const FRESH_LOOK: ReadonlySet<AgentProjectMoveRefusal> = new Set([
	"project_not_registered",
	"source_changing",
]);

/** What a failed move step says, and whether the dialog starts over with a
 * fresh preparation because the refusal changed nothing. */
export interface AgentProjectMoveFailure {
	readonly message: string;
	readonly startOver: boolean;
	/** The message says the move is under way and finishes by itself, which
	 * a reviewed plan's "unconfirmed" sentence would contradict. */
	readonly underWay?: true;
	/** No other destination or retry changes it: a limit of the Agent as it
	 * is, not something that went wrong (#3893). */
	readonly limit?: true;
	/** A state the person ends by running these in a terminal, in order; not
	 * something that went wrong either (#3893). */
	readonly commands?: readonly string[];
}

/** A move step's error, from the backend or across the window bridge, by
 * its step: preparing or previewing, which sends nothing, or a step on a
 * reviewed plan to `project`, as the dialog names it. The error keeps the
 * backend's `details.reasonCode`, `reasonCheck` and `pendingCheck`: a busy
 * session says so, before admission or kept by the stop; a move refused for
 * the agent's own login names why, whether the check before it or the stop
 * found it, and which check of its account's folder failed; and a move the
 * backend already admitted says what it waits on (#2662). */
export function agentProjectMoveFailure(
	cause: unknown,
	step: "prepare" | "plan" = "plan",
	project?: string,
): AgentProjectMoveFailure {
	const fields =
		cause && typeof cause === "object"
			? (cause as {
					code?: unknown;
					submitted?: unknown;
					outcome?: unknown;
					details?: {
						reasonCode?: unknown;
						reasonCheck?: unknown;
						pendingCheck?: unknown;
						backgroundSessionId?: unknown;
						accountFolder?: unknown;
						agentFolder?: unknown;
					};
				})
			: {};
	const code = typeof fields.code === "string" ? fields.code : "";
	const reasonCode = fields.details?.reasonCode;
	const startOver =
		endsAgentProjectMovePlan(code) || fields.submitted === false;
	// The dialog's own look at the source finds the same cause.
	const cannot =
		code === "client_project_move_source_unavailable"
			? "source_changing"
			: agentProjectMoveRefusal(code);
	if (cannot === "background_session") {
		const { backgroundSessionId, agentFolder } = moveBackgroundDetails(
			fields.details,
		);
		return {
			message: backgroundSessionId
				? t("agents.projectMove.backgroundSessionStop")
				: t(CANNOT_MOVE[cannot], { folder: agentFolder ?? "…" }),
			startOver,
			commands: moveBackgroundCommands(fields.details),
		};
	}
	if (cannot)
		return {
			message: t(CANNOT_MOVE[cannot]),
			startOver: startOver || (step === "prepare" && FRESH_LOOK.has(cannot)),
			...(cannot === "version_unsupported" && { limit: true as const }),
		};
	// A move the backend already admitted and still drives says what it
	// waits on, and its plan stays: it isn't applied again.
	const pending =
		step === "plan" && fields.submitted !== false
			? underWayWords({ ...fields, code })
			: undefined;
	if (pending && project)
		return {
			message: t("agents.projectMove.underWay", { project, pending }),
			startOver: false,
			underWay: true,
		};
	if (step === "plan" && fields.outcome === "unconfirmed" && project)
		return {
			message: t("agents.projectMove.unconfirmed", { project }),
			startOver: false,
		};
	if (isSourceBusyRefusal(code, reasonCode)) {
		return { message: t("agents.projectMove.sourceBusy"), startOver };
	}
	if (
		code === PROJECT_ACCOUNTS_NOT_ALLOWED_CODE ||
		code === PROJECT_ACCOUNTS_MOVE_WIDENS_CODE
	) {
		return {
			message: t("agents.projectAccounts.mainWindowOnly"),
			startOver: false,
		};
	}
	// The conversation may be stopped, so the move says only that it didn't
	// happen, not that the agent keeps running.
	const login = ownLoginCause(code, reasonCode, fields.details?.reasonCheck);
	return {
		message: login
			? t("agents.projectMove.loginRefused", { reason: login })
			: t("agents.projectMove.failed"),
		startOver,
	};
}
