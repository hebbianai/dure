import { useCallback, useEffect, useState } from "react";
import { useConversationContinuation } from "@/components/sessions/useConversationContinuation";
import { resumeEndedAgent } from "@/components/sessions/useEndedSessionRecovery";
import { agentBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { useNativeRehostApplying } from "@/lib/agents/terminalLaunchPresentation";
import { t } from "@/lib/i18n";
import { managedAgentAwaitsFirstStart, remoteAgentStartsFreshHere } from "@/lib/sessions/launch/managedAgentFirstStart";
import { checkConversationWriter } from "@/lib/sessions/recovery/conversationWriterCheck";
import { inspectAgentWorktree } from "@/lib/sessions/managed/agentWorktreeInspection";
import {
	sessionStartFailureReason,
	terminalRecoveryFailure,
	terminalRecoveryFailureMessageId,
} from "@/lib/terminal/terminalRecoveryFailure";
import { showErrorToast } from "@/lib/toast";
import { draftAt, useComposerDrafts } from "@/lib/team/composerDrafts";
import { noticeText } from "@/lib/team/teamNotices";
import { workRowKeyOf } from "@/lib/work/agentInWork";
import { sendWriteFirstDraft, writeFirstPlace } from "@/lib/work/sendWriteFirst";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useWorkSideStore } from "@/lib/work/workSideStore";
import { resumeWorkTerminal, writesToWorkTerminal } from "@/lib/work/writeWorkTerminal";
import type { Agent } from "@/types";

/** Why an ended agent didn't come back, in the end bar's words; `named` says
 * the reason too, where nothing else shows it. */
export function resumeFailureText(cause: unknown, named: boolean): string {
	const failure = terminalRecoveryFailure("resume", cause);
	return named && !failure.busy && !failure.heldElsewhere
		? `${t("terminal.recovery.startFailed")} ${sessionStartFailureReason(failure.detail)}`
		: t(terminalRecoveryFailureMessageId(failure, false));
}

export function workFirstStart(agent: Agent | undefined) {
	return agent?.started === false && managedAgentAwaitsFirstStart(agent);
}

/** An empty SSH terminal started in Spaces can still start fresh (#5048).
 * An accepted first prompt must never be replaced by a fresh conversation. */
function startsFresh(agent: Agent | undefined) {
	return writesToWorkTerminal(agent) && !!agent.runtimeBinding.stopFence &&
		!agent.runtimeBinding.initialPromptDigest && remoteAgentStartsFreshHere(agent);
}

export function workResumeLabel(agent: Agent | undefined) {
	return t(startsFresh(agent) ? "agents.conversation.startFresh" : "common.resumeContinue");
}

/** The row, About and the terminal's end bar share the composer's Send
 * lock. After an uncertain submit or a target change only an explicit
 * Send may repeat the message. */
export async function resumeFromWork(agent: Agent, panelId?: string) {
	if (!writesToWorkTerminal(agent) || (!agent.runtimeBinding.stopFence && !agent.started))
		return panelId ? resumeEndedAgent(agent, panelId) : resumeEndedAgent(agent);
	const profile = agentBackendProfileId(agent);
	const place = writeFirstPlace(profile, agent.id);
	const draft = draftAt(useComposerDrafts.getState(), place);
	if (draft.sending) return;
	const needsSend = draft.notice?.reason === "terminal.unconfirmed" || draft.notice?.reason === "terminal.changed";
	if (!needsSend && (draft.body.trim() || draft.files.length)) {
		const sent = await sendWriteFirstDraft(place, { profile, agentId: agent.id, resume: { agent, panelId } });
		if (!sent?.taken) {
			const notice = draftAt(useComposerDrafts.getState(), place).notice;
			if (notice) throw new Error(noticeText(notice, undefined));
			return;
		}
	} else if (startsFresh(agent)) {
		return resumeEndedAgent(agent, panelId);
	} else {
		const result = await resumeWorkTerminal(agent, panelId);
		if ("reason" in result) throw new Error(noticeText(result, undefined));
	}
	const key = workRowKeyOf(agent);
	if (useWorkConversationStore.getState().selected === key)
		useWorkSideStore.getState().openTab(key, "work");
}

/** Resume for an ended agent away from its own view: its Work row and the
 * line above its box (#3407). The same `resumeEndedAgent` its About runs,
 * offered as its end bar offers it: not while another session holds the
 * conversation or goes on with it, or before that is known. A saved worktree
 * that is gone leaves the choice to that end bar, as the reboot recovery
 * does. One at a time; a failure says why in a toast. */
export function useWorkResume(agent: Agent | undefined) {
	const restart = useNativeRehostApplying(agent);
	const continuation = useConversationContinuation(agent);
	// Whether another session writes its conversation: asked once.
	useEffect(() => {
		if (agent) void checkConversationWriter(agent);
	}, [agent]);
	// The create receipt can arrive before the action finishes. Keep its original verb.
	const [pending, setPending] = useState<string>();
	const action = pending ?? (workFirstStart(agent) ? t("plugins.issueTracker.work.start") : workResumeLabel(agent));
	const resume = useCallback(() => {
		if (!agent || pending) return;
		setPending(action);
		void (async () => {
			try {
				if (!writesToWorkTerminal(agent) && (await inspectAgentWorktree(agent.id)) === "missing") {
					showErrorToast(
						t("agents.resume.worktreeMissing", { action: t("terminal.recovery.recreateWorktree") }),
					);
					return;
				}
				await resumeFromWork(agent);
			} catch (cause) {
				showErrorToast(resumeFailureText(cause, agent.runtimeBinding?.source === "ssh"));
			} finally {
				setPending(undefined);
			}
		})();
	}, [agent, pending, action]);
	return {
		...(agent && !restart && continuation.state === "none" ? { resume } : {}),
		resuming: pending !== undefined,
		label: action,
	};
}
