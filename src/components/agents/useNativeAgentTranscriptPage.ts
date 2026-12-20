import { useEffect, useMemo } from "react";
import { useOlderProviderHistory } from "@/components/agents/chat/useOlderProviderHistory";
import { useWorkspaceVisible } from "@/components/workspace/useWorkspaceVisible";
import type { AgentTimelinePageV1 } from "@/lib/agents/chat/agentConversationContract";
import {
	type NativeAgentChatPendingPrompt,
	type NativeAgentChatSnapshot,
	nativeAgentChatPage,
	nativeAgentChatRefreshCursor,
} from "@/lib/agents/chat/nativeAgentChat";
import { nativeTranscriptReads } from "@/lib/agents/chat/nativeTranscriptReads";
import { readProviderConversationTranscript } from "@/lib/ipc/conversations";
import type { NativeAgentTranscriptSource } from "../../../cli/lib/agent-transcript.mjs";

/** A native terminal Agent's provider transcript as the shared chat page,
 * with older history loading on request. The window's read for the
 * conversation's owner (`nativeTranscriptReads`) is read whole when the
 * refresh cursor moves (a new conversation or terminal generation, a turn
 * the Host completed, work starting or stopping). While the Host says the
 * provider works and the view is on screen (its pane is the shown tab of an
 * active Space, and the window is not hidden) it also follows what the
 * provider writes: each change the desktop reports on the transcript's file
 * reads what was appended. Neither runs on a timer. `page` is undefined
 * before the first read and null when the transcript cannot be projected. */
export function useNativeAgentTranscriptPage({
	source,
	ownerKey,
	snapshot,
	terminalEpoch,
	turnCompletedCount,
	working,
	busy,
	shown = true,
	pending,
}: {
	source: NativeAgentTranscriptSource;
	/** The surface's conversation owner (`nativeAgentChatOwnerKey`). */
	ownerKey: string;
	/** The owner's newest read. */
	snapshot: NativeAgentChatSnapshot | undefined;
	/** Absent for an ended conversation whose record names no generation. */
	terminalEpoch: string | undefined;
	turnCompletedCount: string | undefined;
	/** The agent's turn runs: the page shows it responding. */
	working: boolean;
	/** The Host says the provider works (its `activity`): its turn, or work
	 * that turn left. The transcript can still grow then without a turn the
	 * Host sees start: Claude Code runs a queued message as a turn of its own
	 * with no start report, and that turn may end with work still left. */
	busy: boolean;
	/** The surface is the shown one where it lives (a pane's visible tab). */
	shown?: boolean;
	/** The sent prompts the transcript has not shown yet, in order. */
	pending?: readonly NativeAgentChatPendingPrompt[];
}) {
	const { agentId, provider, conversationId } = source;
	const cursor = nativeAgentChatRefreshCursor({
		conversationId,
		terminalEpoch,
		turnCompletedCount,
		working,
	});

	// The cursor is the refresh contract: it changes exactly when the inputs
	// read below (conversation, terminal generation, Host count) change.
	useEffect(() => {
		nativeTranscriptReads.readAt(ownerKey, {
			source: { provider, conversationId },
			cursor,
			turnCompletedCount,
		});
	}, [ownerKey, provider, conversationId, cursor, turnCompletedCount]);

	const visible = useWorkspaceVisible();
	const following = (working || busy) && shown && visible;
	useEffect(() => {
		if (!following) return;
		return nativeTranscriptReads.follow(ownerKey, { provider, conversationId });
	}, [following, ownerKey, provider, conversationId]);

	// Older history loads on request above the newest read, from where that
	// read starts; a newer read that starts elsewhere starts the pages again.
	const older = useOlderProviderHistory(
		{ provider, conversationId },
		snapshot?.transcript.olderCursor,
		(before) =>
			readProviderConversationTranscript(provider, conversationId, {
				includeTools: true,
				before,
			}),
	);
	const olderPages = older.pages?.pages;
	const page = useMemo((): AgentTimelinePageV1 | null | undefined => {
		if (!snapshot) return undefined;
		try {
			return nativeAgentChatPage({
				source: { kind: "local", agentId, provider, conversationId },
				transcript: snapshot.transcript,
				older: olderPages,
				canLoadOlder: true,
				terminalEpoch,
				working,
				pending,
				// This desktop reads a native agent's transcript itself.
				readHere: true,
			});
		} catch {
			return null;
		}
	}, [
		agentId,
		provider,
		conversationId,
		snapshot,
		olderPages,
		terminalEpoch,
		working,
		pending,
	]);
	return { page, older };
}
