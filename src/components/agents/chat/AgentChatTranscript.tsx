import { useMountedCount } from "@/components/common/usePageWork";
import {
	type ComponentProps,
	memo,
	type ReactNode,
	useCallback,
	useEffect,
	useMemo,
	useRef,
	useState,
	useSyncExternalStore,
} from "react";
import { TranscriptContents } from "@/components/agents/chat/AgentChatTimelineRows";
import {
	type ChatTurnFailureRecovery,
	ChatTurnFailureSurfaceProvider,
} from "@/components/agents/chat/ChatTurnFailureActions";
import { ChatAttachmentTargetContext } from "@/components/agents/chat/ChatAttachmentTargetContext";
import {
	type ProviderHistoryGaps,
	ProviderHistoryGapContext,
} from "@/components/agents/chat/ProviderHistoryGapContext";
import {
	type ProviderHistoryPagesState,
	useProviderHistoryPages,
} from "@/components/agents/chat/useOlderProviderHistory";
import { LoadingStatus, PanelStatus } from "@/components/common/PanelStatus";
import { LoadingRow } from "@/components/common/StatusBlocks";
import { Button } from "@/components/ui/button";
import { useWorkspaceVisible } from "@/components/workspace/useWorkspaceVisible";
import type {
	AgentChatLiveText,
	AgentChatSessionView,
} from "@/lib/agents/chat/agentChatSessionView";
import type { AgentPendingRequestV1 } from "@/lib/agents/chat/agentConversationContract";
import {
	CHAT_ATTACHMENTS_ON_THIS_COMPUTER,
	type ChatAttachmentTarget,
} from "@/lib/agents/chat/chatAttachmentTarget";
import {
	chatPageWithProviderHistory,
	type ProviderHistoryPages,
	providerHistoryAnchors,
} from "@/lib/agents/chat/providerHistoryPages";
import { canSessionRetryFailedTurn } from "@/lib/agents/chat/turnFailureRetry";
import { t } from "@/lib/i18n";
import { usePreviousBackendStore } from "@/lib/platform/previousBackend";

/** A Chat Agent's committed conversation, with the provider history older
 * than the seeded window and the gaps between its rows loading on request.
 * What follows the conversation is the caller's: the pane and its large
 * window put the team line, goal and composer below it as `children`; the
 * Work view puts the goal and composer there. A failed turn and the composer
 * below share the pane's `recovery` and one model picker. */
export function AgentChatTranscript({
	session,
	disabled = false,
	typography,
	renderPending,
	onReady,
	shimmer = true,
	recovery,
	offersModelPicker = false,
	attachmentTarget = CHAT_ATTACHMENTS_ON_THIS_COMPUTER,
	children,
}: {
	session: AgentChatSessionView;
	disabled?: boolean;
	/** Base font size (px), unitless line-height, and background; the
	 * transcript and what follows it scale via em-relative type and
	 * inheritance. */
	typography?: { fontSize: number; lineHeight: number; background?: string };
	renderPending?: (request: AgentPendingRequestV1) => ReactNode;
	onReady?: () => void;
	/** Whether the active turn's line may shimmer here. One line shimmers per
	 * pane: while the composer owns it (a launch switch), this is false. */
	shimmer?: boolean;
	/** Credential recoveries the pane offers under a failed turn. */
	recovery?: ChatTurnFailureRecovery;
	/** Whether the composer below can open a model picker, so a failure that
	 * asks for another model may offer it. */
	offersModelPicker?: boolean;
	/** Where the conversation's attached files went, so a message sent to a
	 * Host says so instead of reading them here. */
	attachmentTarget?: ChatAttachmentTarget;
	children?: ReactNode;
}) {
	useMountedCount("chats");
	const visible = useWorkspaceVisible();
	const readyReported = useRef(false);
	const retriedFailureRef = useRef<Set<string>>(new Set());
	const [retriedFailureIds, setRetriedFailureIds] = useState<
		ReadonlySet<string>
	>(() => new Set());
	const retryFailedTurn = useCallback(
		(failureItemId: string, userInput: string) => {
			if (retriedFailureRef.current.has(failureItemId)) return;
			retriedFailureRef.current.add(failureItemId);
			setRetriedFailureIds((previous) => {
				const next = new Set(previous);
				next.add(failureItemId);
				return next;
			});
			void session.queueMessage(userInput).catch(() => {});
		},
		[session],
	);
	const storePage = session.page;
	const anchors = useMemo(
		() => (storePage ? providerHistoryAnchors(storePage) : []),
		[storePage],
	);
	const conversationRef = storePage?.binding.providerConversationRef;
	// History older than the seeded window, and the history a gap between
	// the timeline's rows leaves out, load on request through the backend
	// that owns the session, which holds the provider transcript.
	const history = useProviderHistoryPages(
		storePage && conversationRef
			? {
					provider: storePage.binding.providerId,
					conversationId: conversationRef,
				}
			: undefined,
		anchors,
		session.readProviderHistory,
	);
	const opening = anchors.find((anchor) => anchor.kind === "opening");
	const older: ProviderHistoryPagesState | undefined =
		opening && history.states.get(opening.itemId);
	const openingItemId = opening?.itemId;
	const loadOlderHistory = useCallback(
		() =>
			openingItemId === undefined
				? Promise.resolve()
				: history.load(openingItemId),
		[openingItemId, history.load],
	);
	const gaps = useMemo<ProviderHistoryGaps>(
		() => ({
			states: new Map(
				anchors.flatMap((anchor) => {
					const state = history.states.get(anchor.itemId);
					return anchor.kind === "gap" && state
						? [[anchor.itemId, state] as const]
						: [];
				}),
			),
			load: history.load,
		}),
		[anchors, history.states, history.load],
	);
	const page = useMemo(() => {
		if (!storePage) return storePage;
		// A backend that cannot read it keeps the boundary where it is.
		const loaded = new Map<string, ProviderHistoryPages>();
		for (const [itemId, state] of history.states) {
			if (!state.unavailable) loaded.set(itemId, state.pages);
		}
		return chatPageWithProviderHistory(storePage, loaded);
	}, [storePage, history.states]);
	const isLocalBackend = session.draftIdentity.backendProfileId === "local";
	const updatingData = usePreviousBackendStore(
		({ shown }) => isLocalBackend && shown.updatingData,
	);
	const wasUpdatingData = useRef(updatingData);
	useEffect(() => {
		const finishedUpgrade = wasUpdatingData.current && !updatingData;
		wasUpdatingData.current = updatingData;
		if (finishedUpgrade && !page && session.phase === "error") {
			session.retryConnection();
		}
	}, [page, session, updatingData]);
	useEffect(() => {
		if (session.phase !== "ready" || !page || readyReported.current) return;
		readyReported.current = true;
		onReady?.();
	}, [onReady, page, session.phase]);

	if (
		!page &&
		updatingData &&
		(session.phase === "detached" ||
			session.phase === "connecting" ||
			session.phase === "error")
	) {
		return <LoadingStatus size="sm" label={t("common.backend.updatingData")} />;
	}
	if (
		!page &&
		(session.phase === "detached" || session.phase === "connecting")
	) {
		return (
			<PanelStatus role="status">{t("agents.chat.connecting")}</PanelStatus>
		);
	}
	if (!page && session.phase === "error") {
		return (
			<PanelStatus role="alert">
				<div className="flex flex-col items-center gap-3">
					<span>{session.error ?? t("agents.chat.loadFailed")}</span>
					<div className="flex flex-wrap items-center justify-center gap-2">
						<Button
							size="sm"
							variant="outline"
							onClick={session.retryConnection}
						>
							{t("common.retry")}
						</Button>
					</div>
				</div>
			</PanelStatus>
		);
	}
	if (!page) {
		return (
			<PanelStatus role="alert">{t("agents.chat.loadFailed")}</PanelStatus>
		);
	}
	const shimmerTurn =
		shimmer &&
		session.phase === "ready" &&
		!session.reconnecting &&
		session.activeTurn
			? session.activeTurn
			: undefined;

	return (
		<div
			// No surface of its own: the pane group paints glass/pane with the user's
			// surface alpha, and a second copy here compounded into a solid slab
			// (owner report 2026-09-09).
			className="@container/chat flex h-full min-h-0 flex-col"
			style={
				typography && {
					fontSize: typography.fontSize,
					lineHeight: typography.lineHeight,
					backgroundColor: typography.background,
				}
			}
		>
			{session.reconnecting && (
				<LoadingRow className="border-b border-glass-hairline px-3 py-1.5">
					{t("agents.chat.reconnecting")}
				</LoadingRow>
			)}
			<ChatTurnFailureSurfaceProvider
				recovery={recovery}
				offersModelPicker={offersModelPicker}
				latestFailure={page.latestFailure}
				retryTurn={
					page.latestFailure &&
					canSessionRetryFailedTurn(session, page.latestFailure.itemId, {
						disabled,
						retriedFailureItemIds: retriedFailureIds,
					})
						? retryFailedTurn
						: undefined
				}
			>
				<ProviderHistoryGapContext.Provider value={gaps}>
					<ChatAttachmentTargetContext.Provider value={attachmentTarget}>
						<LiveTranscript
							visible={visible}
							page={page}
							liveText={session.liveText}
							active={Boolean(session.activeTurn)}
							shimmerTurn={shimmerTurn}
							loadingOlder={session.loadingOlder || (older?.loading ?? false)}
							olderHistoryError={
								session.olderHistoryError ??
								(older?.failed ? t("agents.chat.historyBoundary") : undefined)
							}
							// The store's own older rows come first; past them, the
							// provider transcript's.
							onLoadOlder={
								storePage?.hasMore ? session.loadOlder : loadOlderHistory
							}
							renderPending={renderPending}
						/>
					</ChatAttachmentTargetContext.Provider>
				</ProviderHistoryGapContext.Provider>
				{children}
			</ChatTurnFailureSurfaceProvider>
		</div>
	);
}

const subscribeWhileHidden = () => () => {};

/** Keep the mounted list and its scroll position while covered. The session
 * keeps advancing both committed rows and live text. On reveal, read both
 * together before the list measures its new tail. */
const LiveTranscript = memo(
	function LiveTranscript({
		visible,
		page,
		liveText,
		...props
	}: Omit<ComponentProps<typeof TranscriptContents>, "page"> & {
		visible: boolean;
		page: NonNullable<AgentChatSessionView["page"]>;
		liveText: AgentChatLiveText;
	}) {
		const text = useSyncExternalStore(
			visible ? liveText.subscribe : subscribeWhileHidden,
			liveText.read,
		);
		const live = useMemo(() => ({ ...page, liveText: [...text] }), [page, text]);
		return <TranscriptContents {...props} page={live} />;
	},
	(previous, next) =>
		!previous.visible && !next.visible && previous.liveText === next.liveText,
);
