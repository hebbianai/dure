import {
	isConversationHeldElsewhere,
	isManagedCreateStoreBusy,
} from "@/lib/hmux/managed/managedCreateResolution";
import { t } from "@/lib/i18n";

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

/** What the pane says a start failed for: a sentence for the refusals that say
 * how the session on the Host stands, else the cause itself. */
export function sessionStartFailureReason(detail: string): string {
	switch (detail) {
		case "remote_hmux_session_not_found":
			return t("terminal.recovery.sessionNotListed");
		case "managed_exited_conversation_recovery_required":
			return t("terminal.recovery.sessionStillRuns");
		default:
			return detail;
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
