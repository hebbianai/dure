import {
	useCallback,
	useEffect,
	useLayoutEffect,
	useMemo,
	useRef,
	useSyncExternalStore,
} from "react";
import { useRuntimeOwnedValue } from "@/components/agents/useRuntimeOwnedValue";
import {
	type NativeAgentChatPendingPrompt,
	nativeAgentChatLivePending,
	nativeAgentChatPendingAfterRead,
	nativeAgentChatPendingIdleDeadline,
	nativeAgentChatPendingReleased,
} from "@/lib/agents/chat/nativeAgentChat";
import {
	type NativeAgentChatOwned,
	type NativeAgentChatOwner,
	nativeAgentChatOwnedStates,
} from "@/lib/agents/chat/nativeAgentChatOwned";
import type { NativeAgentInputFailure } from "@/lib/agents/chat/nativeAgentInputFailure";
import type { NativeAgentRequestAnswer } from "@/lib/agents/chat/nativeAgentPendingRequest";
import type { NativeAgentChatRest } from "@/lib/agents/chat/nativeAgentComposer";
import { nativeTranscriptReads } from "@/lib/agents/chat/nativeTranscriptReads";

const NONE_SENT: readonly NativeAgentChatPendingPrompt[] = [];

/** The window's shared state of one conversation owner
 * (`nativeAgentChatOwnedStates`), held while this surface shows it. A write
 * made for an owner this surface has since left is dropped, also once the
 * surface shows an owner of the same key again (`useRuntimeOwnedValue`'s
 * rule). */
function useNativeAgentChatOwned(ownerKey: string) {
	// One time this surface shows the owner: its key shown again is another.
	const shown = useMemo(() => ({ ownerKey }), [ownerKey]);
	const held = useRef<{ shown: object; owner: NativeAgentChatOwner }>(undefined);
	useLayoutEffect(() => {
		const owner = nativeAgentChatOwnedStates.hold(shown.ownerKey);
		// Kept after the surface lets go: a send still on its way then tells
		// the surfaces that stay how it ended.
		held.current = { shown, owner };
		return owner.release;
	}, [shown]);
	const values = useSyncExternalStore(
		nativeAgentChatOwnedStates.subscribe,
		useCallback(() => nativeAgentChatOwnedStates.read(ownerKey), [ownerKey]),
	);
	const set = useCallback(
		(patch: NativeAgentChatOwned) => {
			if (held.current?.shown === shown) held.current.owner.set(patch);
		},
		[shown],
	);
	return [values, set] as const;
}

/** The conversation's runtime-owned state, kept by the surface that shows
 * it (the pane, a Work column) rather than by the view: hiding the view or a
 * brief runtime drop (reconnect, a transition) must not forget a sent prompt
 * and offer the composer for it again. The owner is one conversation of one
 * terminal generation (`nativeAgentChatOwnerKey`); a new owner starts empty,
 * and a late write from an older one is dropped. What was sent, a send on
 * its way, a send that failed and when the agent's rest began are the
 * window's for that owner (`nativeAgentChatOwnedStates`): every surface that
 * shows the conversation holds the same, so a prompt one sent is sent for
 * all, and a queued one is released by the rest the first of them saw. The
 * answer to a request stays this surface's own. The transcript read is the
 * window's one for that owner (`nativeTranscriptReads`), which the surface
 * keeps while it shows the conversation. */
export function useNativeAgentChatState(
	ownerKey: string,
	{ idle, turnCompletedCount }: NativeAgentChatRest,
) {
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
	const [owned, setOwned] = useNativeAgentChatOwned(ownerKey);
	const sent = owned.sent ?? NONE_SENT;
	const setPending = useCallback(
		(next: readonly NativeAgentChatPendingPrompt[] | undefined) =>
			setOwned({ sent: next }),
		[setOwned],
	);
	// What a read showed is kept: a long conversation's later reads start
	// further on. Kept before the composer's effects, which write after it.
	const pending = useMemo(
		() => nativeAgentChatPendingAfterRead(sent, snapshot),
		[sent, snapshot],
	);
	useLayoutEffect(() => {
		if (pending !== sent) setPending(pending);
	}, [pending, sent, setPending]);
	const { sendError, sending } = owned;
	const setSendError = useCallback(
		(next: NativeAgentInputFailure | undefined) =>
			setOwned({ sendError: next }),
		[setOwned],
	);
	const setSending = useCallback(
		(next: boolean | undefined) => setOwned({ sending: next }),
		[setOwned],
	);
	// This chat's answer to the approval or question the agent waits on.
	const [requestAnswer, setRequestAnswer] =
		useRuntimeOwnedValue<NativeAgentRequestAnswer>(ownerKey);
	// The rest began when the first surface that holds the owner saw it. One
	// that shows the conversation later joins that rest: its own mounting says
	// nothing of a prompt queued since, which the others still wait for.
	const { idleSinceMs } = owned;
	useEffect(() => {
		const rested = nativeAgentChatOwnedStates.read(ownerKey).idleSinceMs !== undefined;
		if (!idle) {
			// Only the end of a rest: a surface that comes while the agent
			// works says nothing new of the kept read.
			if (rested) nativeTranscriptReads.workBegan(ownerKey);
			setOwned({ idleSinceMs: undefined });
		} else if (!rested) setOwned({ idleSinceMs: Date.now() });
	}, [idle, ownerKey, setOwned]);

	// A queued prompt no read showed is no longer queued once the Host reports
	// the turn (including its queued prompts) at rest. A rest from before its
	// send says nothing of it: the turn it was queued into may not have reached
	// this view yet.
	useEffect(() => {
		if (idleSinceMs === undefined) return;
		const released = nativeAgentChatPendingReleased(
			pending,
			turnCompletedCount,
			{ idleSinceMs },
		);
		if (released !== pending) setPending(released);
	}, [idleSinceMs, pending, turnCompletedCount, setPending]);

	// Prompts nothing recorded (TUI-only input) release the composer once the
	// runtime has stayed idle through the grace period; their rows stay as sent
	// messages. Leaving idle cancels the timer.
	const idleDeadline = nativeAgentChatPendingIdleDeadline(pending, idleSinceMs);
	useEffect(() => {
		if (idleDeadline === undefined) return;
		const timer = setTimeout(
			() =>
				setPending(
					nativeAgentChatPendingReleased(pending, turnCompletedCount, "grace"),
				),
			Math.max(0, idleDeadline - Date.now()),
		);
		return () => clearTimeout(timer);
	}, [pending, turnCompletedCount, idleDeadline, setPending]);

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
		requestAnswer,
		setRequestAnswer,
	};
}

export type NativeAgentChatState = ReturnType<typeof useNativeAgentChatState>;
