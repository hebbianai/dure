import { useCallback, useEffect, useState } from "react";
import { useConversationContinuation } from "@/components/sessions/useConversationContinuation";
import { resumeEndedAgent } from "@/components/sessions/useEndedSessionRecovery";
import { t } from "@/lib/i18n";
import { checkConversationWriter } from "@/lib/sessions/recovery/conversationWriterCheck";
import { inspectAgentWorktree } from "@/lib/sessions/managed/managedRestoreAll";
import {
	sessionStartFailureReason,
	terminalRecoveryFailure,
	terminalRecoveryFailureMessageId,
} from "@/lib/terminal/terminalRecoveryFailure";
import { showErrorToast } from "@/lib/toast";
import type { Agent } from "@/types";

/** Why an ended agent didn't come back, in the end bar's words, which name the
 * reason for an agent on another computer. */
export function resumeFailureText(agent: Agent, cause: unknown): string {
	const failure = terminalRecoveryFailure("resume", cause);
	const remote = agent.runtimeBinding?.source === "ssh";
	return remote && !failure.busy && !failure.heldElsewhere
		? `${t("terminal.recovery.startFailed")} ${sessionStartFailureReason(failure.detail)}`
		: t(terminalRecoveryFailureMessageId(failure, false));
}

/** Resume for an ended agent away from its own view: its Work row and the
 * line above its box (#3407). The same `resumeEndedAgent` its About runs,
 * offered as its end bar offers it: not while another session holds the
 * conversation or goes on with it, or before that is known. A saved worktree
 * that is gone leaves the choice to that end bar, as Restore all does. One at
 * a time; a failure says why in a toast. */
export function useWorkResume(agent: Agent | undefined): { resume?: () => void; resuming: boolean } {
	const continuation = useConversationContinuation(agent);
	// Whether another session writes its conversation: asked once.
	useEffect(() => {
		if (agent) void checkConversationWriter(agent);
	}, [agent]);
	const [resuming, setResuming] = useState(false);
	const resume = useCallback(() => {
		if (!agent || resuming) return;
		setResuming(true);
		void (async () => {
			try {
				if ((await inspectAgentWorktree(agent.id)) === "missing") {
					showErrorToast(
						t("agents.restoreAll.reason.worktreeMissing", { action: t("terminal.recovery.recreateWorktree") }),
					);
					return;
				}
				await resumeEndedAgent(agent);
			} catch (cause) {
				showErrorToast(resumeFailureText(agent, cause));
			} finally {
				setResuming(false);
			}
		})();
	}, [agent, resuming]);
	return { ...(agent && continuation.state === "none" ? { resume } : {}), resuming };
}
