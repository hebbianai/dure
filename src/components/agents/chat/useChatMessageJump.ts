import { useEffect, useRef, useState } from "react";
import {
	askedChatMessagePlace,
	type ChatMessageTarget,
} from "@/lib/agents/chat/chatMessageJump";
import {
	type ChatMessageJumpRequest,
	type ChatSearchReturnBanner,
	useChatMessageJumpStore,
} from "@/lib/agents/chat/chatMessageJumpStore";
import type { AgentTimelineSettledPageV1 } from "@/lib/agents/chat/agentConversationContract";
import { t } from "@/lib/i18n";
import { showToast } from "@/lib/toast";

/** How long a jumped-to message stays highlighted on the timeline. */
const CHAT_JUMP_MARK_MS = 1_800;
/** Maximum older pages loaded automatically while seeking a jumped message. */
const MAX_JUMP_OLDER_PAGES = 64;

interface ActiveChatMessageJumpTarget extends ChatMessageTarget {
	readonly token: number;
}

export interface ChatMessageJumpView {
	readonly jumpTarget?: ActiveChatMessageJumpTarget;
	readonly highlightedTarget?: ChatMessageTarget;
	readonly jumping: boolean;
	readonly returnBanner: ChatSearchReturnBanner | null;
	dismissReturnBanner(): void;
}

/** Coordinates jumping to a specific retained message in a Chat conversation:
 * automatically pages older timeline rows until the target message is loaded
 * with its nearby replies, scrolls it into view, highlights it briefly, and
 * keeps the "Back to search results" bar available while active. */
export function useChatMessageJump({
	backendProfileId,
	interactionSessionId,
	page,
	loadOlder,
}: {
	backendProfileId: string;
	interactionSessionId: string;
	page: AgentTimelineSettledPageV1 | undefined;
	loadOlder: () => Promise<void>;
}): ChatMessageJumpView {
	const storeJump = useChatMessageJumpStore((state) => state.jump);
	const clearJump = useChatMessageJumpStore((state) => state.clearJump);
	const storeBanner = useChatMessageJumpStore((state) => state.returnBanner);
	const dismissReturnBanner = useChatMessageJumpStore(
		(state) => state.dismissReturnBanner,
	);

	const [going, setGoing] = useState<ChatMessageJumpRequest | null>(null);
	// Retain the landed scroll target in state across subsequent commits so
	// `AgentChatVirtualTimeline` keeps a stable `showRow` token while finishing
	// mount/measurement on a newly revealed conversation.
	const [landedJump, setLandedJump] =
		useState<ActiveChatMessageJumpTarget | null>(null);
	const [highlighted, setHighlighted] = useState<ChatMessageTarget | null>(
		null,
	);
	const [pagesRead, setPagesRead] = useState(0);
	const loadOlderRef = useRef(loadOlder);
	loadOlderRef.current = loadOlder;

	useEffect(() => {
		setGoing(null);
		setLandedJump(null);
		setHighlighted(null);
		setPagesRead(0);
	}, [backendProfileId, interactionSessionId]);

	const matchesSession = (
		candidate:
			| { backendProfileId: string; interactionSessionId: string }
			| null
			| undefined,
	) =>
		candidate != null &&
		candidate.backendProfileId === backendProfileId &&
		candidate.interactionSessionId === interactionSessionId;

	const asked = matchesSession(storeJump) ? storeJump : null;
	useEffect(() => {
		if (!asked) return;
		setGoing(asked);
		setPagesRead(0);
		clearJump(asked.id);
	}, [asked, clearJump]);

	const active = matchesSession(going) ? going : null;
	const place = active ? askedChatMessagePlace(page, active) : undefined;

	useEffect(() => {
		if (!active || place !== "here") return;
		setLandedJump({
			timelineEpoch: active.timelineEpoch,
			sequence: active.sequence,
			itemId: active.itemId,
			token: active.id,
		});
		setHighlighted({
			timelineEpoch: active.timelineEpoch,
			sequence: active.sequence,
			itemId: active.itemId,
		});
		setGoing(null);
	}, [active, place]);

	useEffect(() => {
		if (!active || place === undefined || place === "here" || place === "unread")
			return;
		if (place === "gone" || pagesRead >= MAX_JUMP_OLDER_PAGES) {
			showToast(t("search.message.notFound"));
			setGoing(null);
			return;
		}
		let current = true;
		void loadOlderRef
			.current()
			.then(() => {
				if (current) setPagesRead((count) => count + 1);
			})
			.catch(() => {
				if (!current) return;
				showToast(t("search.message.notFound"));
				setGoing(null);
			});
		return () => {
			current = false;
		};
	}, [active, place, pagesRead]);

	useEffect(() => {
		if (!highlighted) return;
		const timer = setTimeout(() => setHighlighted(null), CHAT_JUMP_MARK_MS);
		return () => clearTimeout(timer);
	}, [highlighted]);

	const returnBanner = matchesSession(storeBanner) ? storeBanner : null;

	return {
		jumpTarget: landedJump ?? undefined,
		highlightedTarget: highlighted ?? undefined,
		jumping: active !== null && place !== "here",
		returnBanner,
		dismissReturnBanner,
	};
}
