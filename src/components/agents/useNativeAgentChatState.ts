import {
	useCallback,
	useEffect,
	useLayoutEffect,
	useMemo,
	useState,
	useSyncExternalStore,
} from "react";
import { useRuntimeOwnedValue } from "@/components/agents/useRuntimeOwnedValue";
import type { NativeAgentApprovalAnswer } from "@/lib/agents/chat/nativeAgentApproval";
import {
	type NativeAgentChatPendingPrompt,
	type NativeAgentInputFailure,
	nativeAgentChatLivePending,
	nativeAgentChatPendingAfterRead,
	nativeAgentChatPendingIdleDeadline,
} from "@/lib/agents/chat/nativeAgentChat";
import { nativeTranscriptReads } from "@/lib/agents/chat/nativeTranscriptReads";

const NONE_SENT: readonly NativeAgentChatPendingPrompt[] = [];

/** The conversation's runtime-owned state, kept by the surface that shows
 * it (the pane, a Work column) rather than by the view: hiding the view or a
 * brief runtime drop (reconnect, a transition) must not forget a sent prompt
 * and offer the composer for it again. The owner is one conversation of one
 * terminal generation (`nativeAgentChatOwnerKey`); a new owner starts empty,
 * and a late write from an older one is dropped. The transcript read is the
 * window's one for that owner (`nativeTranscriptReads`), which the surface
 * keeps while it shows the conversation. */
export function useNativeAgentChatState(ownerKey: string, idle: boolean) {
	// Kept before the views inside read through it: their effects run first.
	useLayoutEffect(() => nativeTranscriptReads.retain(ownerKey), [ownerKey]);
	const snapshot = useSyncExternalStore(
		nativeTranscriptReads.subscribe,
		useCallback(() => nativeTranscriptReads.snapshot(ownerKey), [ownerKey]),
	);
	const readFailure = useSyncExternalStore(
		nativeTranscriptReads.subscribe,
		useCallback(() => nativeTranscriptReads.readFailure(ownerKey), [ownerKey]),
	);
	const [sent = NONE_SENT, setPending] =
		useRuntimeOwnedValue<readonly NativeAgentChatPendingPrompt[]>(ownerKey);
	// What a read showed is kept: a long conversation's later reads start
	// further on. Kept before the composer's effects, which write after it.
	const pending = useMemo(
		() => nativeAgentChatPendingAfterRead(sent, snapshot),
		[sent, snapshot],
	);
	useLayoutEffect(() => {
		if (pending !== sent) setPending(pending);
	}, [pending, sent, setPending]);
	const [sendError, setSendError] =
		useRuntimeOwnedValue<NativeAgentInputFailure>(ownerKey);
	const [sending, setSending] = useRuntimeOwnedValue<boolean>(ownerKey);
	const [approvalAnswer, setApprovalAnswer] =
		useRuntimeOwnedValue<NativeAgentApprovalAnswer>(ownerKey);
	const [idleSinceMs, setIdleSinceMs] = useState<number>();

	useEffect(() => {
		setIdleSinceMs(idle ? Date.now() : undefined);
	}, [idle]);

	// Prompts nothing recorded (TUI-only input) release the composer once the
	// runtime has stayed idle through the grace period; their rows stay as sent
	// messages. Leaving idle cancels the timer.
	const idleDeadline = nativeAgentChatPendingIdleDeadline(pending, idleSinceMs);
	useEffect(() => {
		if (idleDeadline === undefined) return;
		const timer = setTimeout(
			() =>
				setPending(pending.map((prompt) => ({ ...prompt, released: true }))),
			Math.max(0, idleDeadline - Date.now()),
		);
		return () => clearTimeout(timer);
	}, [pending, idleDeadline, setPending]);

	const livePending = useMemo(
		() => nativeAgentChatLivePending(pending, snapshot),
		[pending, snapshot],
	);

	return {
		ownerKey,
		snapshot,
		readFailure,
		pending,
		/** The sent prompts the newest read has not shown, in order. */
		livePending,
		setPending,
		sendError,
		setSendError,
		sending: sending === true,
		setSending,
		approvalAnswer,
		setApprovalAnswer,
	};
}

export type NativeAgentChatState = ReturnType<typeof useNativeAgentChatState>;
