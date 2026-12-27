import {
	type ActionErrorPresentation,
	presentBackendRefusal,
} from "@/lib/agents/chat/actionErrorPresentation";
import {
	type ChatProviderExit,
	waitingRestart,
} from "@/lib/agents/chat/agentChatRuntimeRecovery";
import type { AgentChatProviderResume } from "@/lib/agents/chat/agentChatSessionView";
import { sessionExitNotice } from "@/lib/agents/chat/lifecycleRowPresentation";
import { FOLDER_GONE } from "@/lib/agents/startStepWords";
import { t } from "@/lib/i18n";
import { momentLabel } from "@/lib/ui/moment";

/** How the composer presents an exited provider and its Resume. */
export interface ProviderExitNotice {
	/** That the session ended, with how it ended as the detail; once the
	 * backend refused to start it for a message, that the draft stays until
	 * a Resume. */
	readonly ended: ActionErrorPresentation;
	/** What became of the last Resume, when it did not bring the session
	 * back. Before a Resume answers a wait on the session's own login, that
	 * login, as a Resume refused for it reads (#3475). */
	readonly outcome?: ActionErrorPresentation;
	/** What the queued prompt waits on, when that is a Resume or a person's
	 * fix and then a Resume. It stays above a Resume's answer (#3475). */
	readonly cause?: ActionErrorPresentation;
	readonly action: string;
	/** A Resume is running; the action waits for it. */
	readonly pending: boolean;
	/** Until when the backend starts nothing for the session, so Resume
	 * waits too: the detail names the time. Absent once it has passed. */
	readonly heldUntilMs?: number;
	/** The Agent rests: nothing went wrong. */
	readonly resting?: true;
}

/** A `relaunched` Resume whose exit is still current is waiting for the
 * conversation to show the runtime it started. */
const RESUME_PRESENTATION = {
	idle: { action: "agents.chat.resumeSession", pending: false },
	resuming: { action: "agents.chat.resumingSession", pending: true },
	relaunched: { action: "agents.chat.resumingSession", pending: true },
	not_restarted: {
		action: "agents.chat.resumeSession",
		pending: false,
		outcome: "agents.chat.resumeNotRestarted",
	},
	failed: {
		action: "agents.chat.resumeSession",
		pending: false,
		outcome: "agents.chat.resumeFailed",
	},
} as const satisfies Record<
	AgentChatProviderResume["state"] | "idle",
	{ action: string; pending: boolean; outcome?: string }
>;

/** Why a Chat whose queued prompt waits on a Resume, or on a person's fix
 * and then a Resume, ended (#3475). */
const WAIT_CAUSE = {
	resume: "agents.chat.runtimeRepair.startCause",
	person: "agents.chat.waitsForFix",
} as const;

export function presentProviderExit(
	exit: ChatProviderExit,
	resume: AgentChatProviderResume | undefined,
	/** The backend refused a message for this ended session. */
	sendRefused = false,
	nowMs: number = Date.now(),
	/** Since when the Agent rests (#3928): its backend ended the session, and
	 * a message or Resume starts it again. */
	restingSinceMs?: number,
): ProviderExitNotice {
	// A Resume answers only the exit it was asked for.
	const answered = resume?.exitItemId === exit.itemId ? resume : undefined;
	const presentation = RESUME_PRESENTATION[answered?.state ?? "idle"];
	// What the queued prompt waits on says why it ended. A login's words read
	// as a Resume refused for that login, so a Resume's own answer, which
	// carries the backend's words, replaces them; what a Resume or a person's
	// fix waits on stays above that answer. Its code is never shown.
	const waiting = waitingRestart(exit.wait);
	// Older hosts name a missing folder only on the queued input's wait.
	// A different refusal from a later Resume takes precedence.
	const failed = answered?.state === "failed" ? answered.refusal : undefined;
	const folderGone =
		failed?.folderGone ||
		(waiting?.kind === "person" &&
			exit.wait?.code === FOLDER_GONE &&
			(!answered || failed?.code === "agent_conversation_request_invalid"));
	// A refusal that names the failed check of the account's folder says
	// what to do in full, so its code isn't shown under it (#2662).
	const refusal = !failed || folderGone
		? undefined
		: failed.check
			? { message: failed.message }
			: presentBackendRefusal(failed);
	const resting = restingSinceMs !== undefined && !sendRefused && !exit.reason && !exit.wait && !folderGone;
	const cause = folderGone
		? "agents.chat.restoreFolder"
		: waiting && waiting.kind !== "login"
			? WAIT_CAUSE[waiting.kind]
			: undefined;
	return {
		ended: {
			message: sendRefused
				? t("agents.chat.providerExited")
				: resting
					? t("sessions.recovery.resting", { time: momentLabel(restingSinceMs, nowMs) })
					: t("sessions.recovery.ended"),
			...(exit.reason && sessionExitNotice(exit.reason, exit.heldUntilMs)),
		},
		...(resting ? { resting } : {}),
		action: t(presentation.action),
		pending: presentation.pending,
		...(exit.heldUntilMs !== undefined &&
			nowMs < exit.heldUntilMs && { heldUntilMs: exit.heldUntilMs }),
		...(!folderGone && "outcome" in presentation && {
			outcome: {
				message: t(presentation.outcome, { reason: refusal?.message ?? "" }),
				...(refusal?.detail && { detail: refusal.detail }),
			},
		}),
		...(waiting?.kind === "login" &&
			!("outcome" in presentation) && {
				outcome: {
					message: t("agents.chat.resumeFailed", { reason: waiting.message }),
				},
			}),
		...(cause && { cause: { message: t(cause) } }),
	};
}
