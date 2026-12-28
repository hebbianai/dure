import { serverSignInNeeded } from "@/lib/agents/serverSignIn";
import {
	CONVERSATION_WRITER_CONFLICT_CODE,
	isConversationHeldElsewhere,
	isManagedCreateStoreBusy,
} from "@/lib/hmux/managed/managedCreateResolution";
import { t } from "@/lib/i18n";
import { hostToolsSentence } from "@/lib/ssh/hostToolsFailure";

export type TerminalRecoveryOperation = "resume" | "recreate";

/** A refused recovery action. The visible line names a reason the user can act
 * on; the raw cause stays in the error details they can open or copy. */
export interface TerminalRecoveryFailure {
	readonly operation: TerminalRecoveryOperation;
	readonly detail: string;
	/** The backend was too busy to start the session and changed nothing. */
	readonly busy: boolean;
	/** Another live session holds the conversation: no retry can work. */
	readonly heldElsewhere: boolean;
}

export function terminalRecoveryFailure(
	operation: TerminalRecoveryOperation,
	cause: unknown,
): TerminalRecoveryFailure {
	return {
		operation,
		detail: cause instanceof Error ? cause.message : String(cause),
		busy: isManagedCreateStoreBusy(cause),
		heldElsewhere: isConversationHeldElsewhere(cause),
	};
}

/** What a person reads a start failed for: a sentence for the refusals about
 * the session or its conversation, else the cause itself. */
export function sessionStartFailureReason(detail: string): string {
	// The pane keeps a start's cause as text, not as the error it was.
	if (detail.startsWith(CONVERSATION_WRITER_CONFLICT_CODE)) {
		return t("terminal.recovery.heldElsewhere");
	}
	const signIn = serverSignInNeeded(detail);
	if (signIn) return signIn;
	switch (detail) {
		// Not "still runs": a Host process that died, as in a reboot, leaves its
		// session listed as ready.
		case "managed_exited_conversation_recovery_required":
		case "remote_hmux_session_not_found":
		case "agent_runtime_source_not_ended":
			return t("terminal.recovery.sessionEndUnconfirmed");
		default:
			return hostToolsSentence(detail) ?? detail;
	}
}

export function terminalRecoveryFailureMessageId(
	failure: TerminalRecoveryFailure | undefined,
	reconnects: boolean,
): string {
	if (failure?.heldElsewhere) return "terminal.recovery.heldElsewhere";
	if (failure?.operation === "recreate") {
		return "terminal.recovery.worktreeRecreateFailed";
	}
	if (reconnects) return "terminal.recovery.reconnectFailed";
	return failure?.busy
		? "terminal.recovery.resumeBusy"
		: "terminal.recovery.resumeFailed";
}
