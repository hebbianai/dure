import { useMountedCount } from "@/components/common/usePageWork";
import {
	type ComponentProps,
	memo,
	type ReactNode,
	useCallback,
	useEffect,
	useMemo,
	useRef,
	useSyncExternalStore,
} from "react";
import { TranscriptContents } from "@/components/agents/chat/AgentChatTimelineRows";
import { ChatCloudStepCheck, ChatCloudStepOwner } from "@/components/agents/chat/ChatTurnFooter";
import { useCloudStepCheck } from "@/components/agents/chat/useCloudStepCheck";
import { ChatCloudQuestionContext } from "@/components/agents/chat/ChatCloudBranch";
import {
	type ChatTurnFailureRecovery,
	ChatTurnFailureSurfaceProvider,
} from "@/components/agents/chat/ChatTurnFailureActions";
import { ChatLoginContext } from "@/components/agents/chat/ChatGoOnByItself";
import { ChatAttachmentTargetContext } from "@/components/agents/chat/ChatAttachmentTargetContext";
import { CHAT_COMPOSER_BOX, ChatComposerPlace, KeptClear } from "@/components/agents/chat/ChatComposerShell";
import { ChatRuntimeRepairNotice, type ChatRuntimeRepairView } from "@/components/agents/chat/ChatRuntimeRepairNotice";
import { UnsentChatInputs } from "@/components/agents/chat/ChatComposerQueue";
import {
	type ProviderHistoryGaps,
	ProviderHistoryGapContext,
} from "@/components/agents/chat/ProviderHistoryGapContext";
import {
	type ProviderHistoryPagesState,
	useProviderHistoryPages,
} from "@/components/agents/chat/useOlderProviderHistory";
import { useToldToGoOn } from "@/components/agents/chat/useGoOn";
import { useCloudQuestion } from "@/components/agents/chat/useCloudQuestion";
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
import { useCloudStepOwner } from "@/lib/agents/chat/cloudStep";
import {
	canGoOnFromFailedTurn,
	canResendFailedTurn,
	failedTurnHeldDeleted,
	unconfirmedToSendAgain,
} from "@/lib/agents/chat/failedTurnResend";
import { t } from "@/lib/i18n";
import { useBackendStart, usePreviousBackendStore, useReadAtBackendStart } from "@/lib/platform/previousBackend";
import { backendWaitWords } from "@/lib/work/conversationWait";

/** A Chat Agent's committed conversation, with the provider history older
 * than the seeded window and the gaps between its rows loading on request.
 * What follows the conversation is the caller's: the pane and its large
 * window put the team line, goal and composer below it as `children`; the
 * Work view puts the goal and composer there. A failed turn and the composer
 * below share the pane's `recovery` and one model picker. */
export function AgentChatTranscript({
	session,
	typography,
	renderPending,
	onReady,
	shimmer = true,
	recovery,
	offersModelPicker = false,
	composerClosed: locked = false,
	runtimeRepair,
	boxesFailedTurn = false,
	attachmentTarget = CHAT_ATTACHMENTS_ON_THIS_COMPUTER,
	children,
}: {
	session: AgentChatSessionView;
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
	/** Whether the surface closes the composer below, so a failed turn does
	 * not offer to send its message again either. */
	composerClosed?: boolean;
	/** A writer can hold a wake before the first page arrives. A continued
	 * conversation replaces this Agent's composer even with a page. */
	runtimeRepair?: ChatRuntimeRepairView;
	/** Whether the latest failed turn stands in a box here, with its ways on.
	 * Work has that box over its message box instead. */
	boxesFailedTurn?: boolean;
	/** Where the conversation's attached files went, so a message sent to a
	 * Host says so instead of reading them here. */
	attachmentTarget?: ChatAttachmentTarget;
	children?: ReactNode;
}) {
	useMountedCount("chats");
	const continued = !!runtimeRepair?.continuedIn;
	const composerClosed = continued || locked;
	const visible = useWorkspaceVisible();
	const readyReported = useRef(false);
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
	const { resendFailedTurn } = session;
	const resendRef = useRef(resendFailedTurn);
	resendRef.current = resendFailedTurn;
	// The session says why a send did not go, above the composer.
	const resend = useCallback(
		() => void resendRef.current().catch(() => {}),
		[],
	);
	const toldInWork = useToldToGoOn(
		session.draftIdentity.backendProfileId,
		session.draftIdentity.agentId,
		storePage?.latestFailure?.itemId,
	);
	const canGoOn = boxesFailedTurn && !toldInWork && canGoOnFromFailedTurn(session, composerClosed);
	const goOn = useMemo(
		() =>
			canGoOn
				? {
						run: () => void resendRef.current(t("agents.chat.recovery.goOnMessage")).catch(() => {}),
						told: false,
					}
				: undefined,
		[canGoOn],
	);
	const { available, sent } = unconfirmedToSendAgain(session, composerClosed);
	const { sendUnconfirmedAgain } = session;
	const sendAgainRef = useRef(sendUnconfirmedAgain);
	sendAgainRef.current = sendUnconfirmedAgain;
	const sendAgain = useCallback(
		(clientMessageId: string) =>
			void sendAgainRef.current(clientMessageId).catch(() => {}),
		[],
	);
	const cloudQuestion = useCloudQuestion(
		session,
		composerClosed || session.liveText.read().length > 0,
	);
	const cloudStepOwner = useCloudStepOwner(session.draftIdentity);
	const { backendProfileId } = session.draftIdentity;
	const binding = storePage?.binding;
	const chatLogin = useMemo(
		() => binding && { backendProfileId, binding },
		[backendProfileId, binding],
	);
	const canResend = canResendFailedTurn(
		session,
		composerClosed || session.liveText.read().length > 0,
	);
	const cloudStepCheck = useCloudStepCheck(session, canResend ? resend : undefined);
	const isLocalBackend = session.draftIdentity.backendProfileId === "local";
	const updatingData = usePreviousBackendStore(
		({ shown }) => isLocalBackend && shown.updatingData,
	);
	const starting = useReadAtBackendStart(
		session.draftIdentity.backendProfileId,
		!page && session.phase === "error",
		session.retryConnection,
	);
	const startFailed = useBackendStart(session.draftIdentity.backendProfileId) === "failed";
	useEffect(() => {
		if (session.phase !== "ready" || !page || readyReported.current) return;
		readyReported.current = true;
		onReady?.();
	}, [onReady, page, session.phase]);

	const notice = runtimeRepair && (continued || (!page && runtimeRepair.conversationHolderSessionId)) && (
		<ChatComposerPlace>
			<div className={`mx-auto w-full max-w-3xl ${CHAT_COMPOSER_BOX}`}>
				<ChatRuntimeRepairNotice view={runtimeRepair} disabled={locked} />
				{continued && <UnsentChatInputs session={session} />}
			</div>
		</ChatComposerPlace>
	);
	const withNotice = (status: ReactNode) => notice ? (
		<div className="flex h-full flex-col">
			<div className="min-h-0 flex-1 overflow-y-auto">{status}</div>
			{notice}
		</div>
	) : status;
	if (
		!page &&
		updatingData &&
		(session.phase === "detached" ||
			session.phase === "connecting" ||
			session.phase === "error")
	) {
		return withNotice(<LoadingStatus size="sm" label={t("common.backend.updatingData")} />);
	}
	const wait = session.backendWait;
	const words = wait && wait !== "waiting" ? backendWaitWords(wait, session.backendServer) : undefined;
	if (!page && !starting && wait === "busy") return withNotice(<PanelStatus role="status">{words}</PanelStatus>);
	if (!page && (starting || wait === "waiting" || (!wait && (session.phase === "detached" || session.phase === "connecting")))) {
		return withNotice(
			<PanelStatus role="status">{t("agents.chat.connecting")}</PanelStatus>
		);
	}
	if (!page && (session.phase === "error" || wait === "unreachable")) {
		return withNotice(
			<PanelStatus role="alert">
				<div className="flex flex-col items-center gap-3">
					<span>
						{startFailed
							? t("agents.chat.backendNotStarted")
							: (words ?? session.error ?? t("agents.chat.loadFailed"))}
					</span>
					<div className="flex flex-wrap items-center justify-center gap-2">
						<Button
							size="sm"
							variant="outline"
							className="text-foreground"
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
		return withNotice(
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
			{words && <div role="status" className="px-3 py-1.5 text-meta text-muted-foreground">{words}</div>}
			{!wait && session.reconnecting && (
				<LoadingRow className="border-b border-glass-hairline px-3 py-1.5">
					{t("agents.chat.reconnecting")}
				</LoadingRow>
			)}
			<ChatTurnFailureSurfaceProvider
				recovery={continued ? undefined : recovery}
				offersModelPicker={!continued && offersModelPicker}
				resend={canResend ? resend : undefined}
				heldDeleted={failedTurnHeldDeleted(session)}
				goOn={goOn}
				boxed={boxesFailedTurn}
				sendAgainFor={available.size ? new Set(available.keys()) : undefined}
				sentAgain={sent}
				sendAgain={sendAgain}
			>
				<ProviderHistoryGapContext.Provider value={gaps}>
					<ChatAttachmentTargetContext.Provider value={attachmentTarget}>
						<ChatCloudStepOwner.Provider value={conversationRef ? null : cloudStepOwner}>
						<ChatCloudStepCheck.Provider value={conversationRef ? undefined : cloudStepCheck}>
						<ChatCloudQuestionContext.Provider value={cloudQuestion}>
						<ChatLoginContext.Provider value={chatLogin}>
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
								renderPending={continued ? undefined : renderPending}
							/>
						</ChatLoginContext.Provider>
						</ChatCloudQuestionContext.Provider>
						</ChatCloudStepCheck.Provider>
						</ChatCloudStepOwner.Provider>
					</ChatAttachmentTargetContext.Provider>
				</ProviderHistoryGapContext.Provider>
				<KeptClear className="flex flex-col">{notice || children}</KeptClear>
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
