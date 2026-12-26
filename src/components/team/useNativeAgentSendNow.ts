import { useCallback, useEffect, useRef, useState } from "react";
import { useIndexedAgent } from "@/components/agents/useAgentIndex";
import { nativeAgentPromptBackendProfileId } from "@/lib/agents/chat/nativeAgentChat";
import { t } from "@/lib/i18n";
import { flushNativeAgentQueuedInput } from "@/lib/ipc/dureAgentNativeInput";
import type { TeamPrincipal } from "@/lib/team/teamModel";
import { showErrorToast } from "@/lib/toast";
import { canSendQueuedNow } from "@/lib/work/nativeSendNow";
import { useStore } from "@/store";

const SENT_CONFIRMATION_MS = 2_500;

/** Offers a one-click guarded immediate-send (`Alt+M`) for a working native
 * Antigravity terminal agent when the person has an unanswered message waiting. */
export function useNativeAgentSendNow(
	partner: TeamPrincipal | undefined,
	hasUnansweredMessage: boolean,
	onSent?: () => void,
) {
	const agentId = partner?.kind === "agent" ? partner.agentId : undefined;
	const agent = useIndexedAgent(agentId ?? "");
	const runtime = useStore((state) =>
		agent ? state.sessionAgentRuntimeState[agent.sessionId] : undefined,
	);
	const available = canSendQueuedNow(agent, runtime, hasUnansweredMessage);
	const [sending, setSending] = useState(false);
	const [sent, setSent] = useState(false);
	const timerRef = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);

	useEffect(() => {
		setSent(false);
		if (timerRef.current !== undefined) {
			clearTimeout(timerRef.current);
			timerRef.current = undefined;
		}
	}, [agentId, available]);

	useEffect(
		() => () => {
			if (timerRef.current !== undefined) clearTimeout(timerRef.current);
		},
		[],
	);

	const sendNow = useCallback(async () => {
		if (!available || !agent || !runtime || sending) return;
		setSending(true);
		try {
			await flushNativeAgentQueuedInput({
				agentId: agent.id,
				backendProfileId: nativeAgentPromptBackendProfileId(agent),
				expectedTerminalEpoch: runtime.terminalEpoch,
			});
			setSent(true);
			if (timerRef.current !== undefined) clearTimeout(timerRef.current);
			timerRef.current = setTimeout(() => {
				timerRef.current = undefined;
				setSent(false);
			}, SENT_CONFIRMATION_MS);
			onSent?.();
		} catch {
			showErrorToast(t("work.conversation.sendNowFailed"));
		} finally {
			setSending(false);
		}
	}, [available, agent, runtime, sending, onSent]);

	return { available, sending, sent, sendNow };
}
