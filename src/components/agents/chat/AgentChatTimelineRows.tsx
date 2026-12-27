import { Cloud, Copy, Info } from "lucide-react";
import { createContext, memo, type ReactNode, useContext, useMemo } from "react";
import {
	AgentChatVirtualTimeline,
	type ChatTimelineContent,
} from "@/components/agents/chat/AgentChatVirtualTimeline";
import { AnsweredRequestRow } from "@/components/agents/chat/AnsweredRequestRow";
import { ChatConversationSummary } from "@/components/agents/chat/ChatConversationSummary";
import { ChatDeliveryUnconfirmed } from "@/components/agents/chat/ChatDeliveryUnconfirmed";
import { ChatDisclosure } from "@/components/agents/chat/ChatDisclosure";
import { ChatInboxWake } from "@/components/agents/chat/ChatInboxWake";
import { useChatCompaction } from "@/components/team/useAgentNow";
import { ChatRespondingLine } from "@/components/agents/chat/ChatRespondingLine";
import { ChatNotice } from "@/components/agents/chat/ChatNotice";
import {
	ChatCloudChanges,
	ChatCloudPushRequest,
	ChatCloudResult,
} from "@/components/agents/chat/ChatCloudBranch";
import { ChatSkippedHooks } from "@/components/agents/chat/ChatSkippedHooks";
import { ChatSystemRow } from "@/components/agents/chat/ChatSystemRow";
import { viewedPicture } from "@/components/agents/chat/ChatMessageImages";
import {
	CompactionCaption,
	UserBubble,
	presentBubble,
	readAgentMessageImage,
} from "@/components/agents/chat/ChatUserBubble";
import { MessagePictures, type ViewedPicture } from "@/components/agents/chat/MessagePictures";
import { ChatMarkdown } from "@/components/agents/chat/ChatMarkdown";
import { ChatToolBurst } from "@/components/agents/chat/ChatToolBurst";
import { useProviderHistoryGap } from "@/components/agents/chat/ProviderHistoryGapContext";
import { useMessageFilesHost } from "@/components/agents/chat/ChatAttachmentTargetContext";
import { CodeBlock } from "@/components/common/CodeBlock";
import { EmptyHint } from "@/components/common/StatusBlocks";
import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import { Button } from "@/components/ui/button";
import {
	ChatTurnFailureActions,
	recoveryMoveText,
	TurnFailureDetailLine,
	useChatRecoveryMove,
	useLatestTurnFailure,
} from "@/components/agents/chat/ChatTurnFailureActions";
import { ErrorText } from "@/components/ui/error-text";
import { IconButton } from "@/components/ui/icon-button";
import {
	type AgentChatActiveTurnV1,
	type AgentChatProjectedRow,
	type AgentChatTranscriptTailFacts,
	type AgentChatTurnBlock,
	projectAgentChatTranscript,
	splitWaitingInputs,
	transcriptTailFacts,
} from "@/lib/agents/chat/agentChatProjection";
import {
	type AgentChatTimelineItem,
	agentChatTimelineItems,
} from "@/lib/agents/chat/agentChatTimelineItems";
import type {
	AgentPendingRequestV1,
	AgentTimelineItemBodyV1,
	AgentTimelinePageV1,
} from "@/lib/agents/chat/agentConversationContract";
import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationTypes";
import {
	formatWorkedDuration,
	opaqueJsonText,
} from "@/lib/agents/chat/chatFormat";
import {
	presentLifecycleRow,
	sessionExitDetail,
	sessionHeldUntil,
} from "@/lib/agents/chat/lifecycleRowPresentation";
import {
	readCloudChangesWaiting,
	readCloudPushRequest,
	readCloudResult,
} from "@/lib/agents/chat/cloudResult";
import { useCloudStep } from "@/lib/agents/chat/cloudStep";
import { CHAT_QUIET_ACTION } from "@/lib/ui/chatQuietAction";
import { readSkippedHooks } from "@/lib/agents/chat/skippedHooks";
import { joinUnconfirmedDeliveries } from "@/lib/agents/chat/unconfirmedDelivery";
import {
	type PlanStepState,
	presentPlan,
} from "@/lib/agents/chat/planPresentation";
import {
	parseTurnFailureReason,
	presentTurnFailure,
	turnErrorDetail,
} from "@/lib/agents/chat/turnFailureReason";
import { messageLang, resolveText, t } from "@/lib/i18n";
import { copyTextToClipboard } from "@/lib/platform/clipboardWrite";
import { waitingPrompts } from "../../../../cli/lib/contracts/agent-prompt-take-up.mjs";
import { cloudContactLost } from "../../../../cli/lib/contracts/agent-session-exit.mjs";

/** Every picture the conversation's bubbles show, in its order, the waiting
 * messages last as they sit (#3114). */
function conversationPictures(
	rows: readonly AgentTimelineRowV1[],
	waiting: readonly { markdown: string }[],
	filesHost: string | undefined,
): ViewedPicture[] {
	const bubbles = [
		...rows.flatMap(({ item: { body } }) =>
			body.type === "message" && body.role !== "assistant"
				? [{ markdown: body.markdown, images: body.images }]
				: [],
		),
		...waiting.map(({ markdown }) => ({ markdown, images: undefined })),
	];
	return bubbles.flatMap(({ markdown, images }) =>
		presentBubble(markdown, images, filesHost).message.images.map((image) =>
			viewedPicture(image, readAgentMessageImage),
		),
	);
}

function lifecycleLabel(
	body: Extract<AgentTimelineItemBodyV1, { type: "lifecycle" }>,
) {
	return t(`agents.chat.lifecycle.${body.state}`);
}

/** Quiet centered notice row (history boundary, lifecycle transitions). */
function CenteredNotice({ children }: { children: ReactNode }) {
	return (
		<div className="flex flex-wrap items-center justify-center gap-x-2 py-0.5 text-center text-[0.85em] text-muted-foreground">
			{children}
		</div>
	);
}

const PLAN_STEP_DOT_CLASS: Readonly<Record<PlanStepState, string>> = {
	done: "border-muted-foreground/60 bg-muted-foreground/60",
	active: "border-foreground",
	pending: "border-muted-foreground/60",
};

const PLAN_STEP_TEXT_CLASS: Readonly<Record<PlanStepState, string>> = {
	done: "text-muted-foreground line-through decoration-muted-foreground/40",
	active: "font-medium text-foreground",
	pending: "text-muted-foreground",
};

function PlanRow({
	body,
	rowKey,
}: {
	body: Extract<AgentTimelineItemBodyV1, { type: "plan" }>;
	rowKey: string;
}) {
	const plan = presentPlan(body.value);
	if (!plan) {
		return (
			<ChatDisclosure
				disclosureKey={`plan:${rowKey}`}
				className="w-full text-[0.92em]"
			>
				{(expanded) => (
					<>
						<summary className="cursor-pointer text-muted-foreground select-none hover:text-foreground/75">
							{t("agents.chat.plan")}
						</summary>
						{expanded && (
							<CodeBlock className="mt-1.5" maxHeightClass="max-h-64">
								{opaqueJsonText(body.value)}
							</CodeBlock>
						)}
					</>
				)}
			</ChatDisclosure>
		);
	}
	return (
		<section className="w-full">
			<h4 className="text-[0.77em] font-medium tracking-[0.14em] text-muted-foreground uppercase">
				{t("agents.chat.plan")}
			</h4>
			{plan.explanation && (
				<p data-selectable className="mt-1 text-[0.92em] text-muted-foreground">
					{plan.explanation}
				</p>
			)}
			<ul className="mt-1.5 flex flex-col gap-1 text-[0.92em]">
				{plan.steps.map((step, index) => (
					<li
						key={`${index}:${step.text}`}
						className="flex items-baseline gap-2.5"
					>
						<span
							aria-hidden="true"
							className={`size-2 shrink-0 translate-y-px rounded-full border ${PLAN_STEP_DOT_CLASS[step.state]}`}
						/>
						<span
							data-selectable
							className={`min-w-0 break-words ${PLAN_STEP_TEXT_CLASS[step.state]}`}
						>
							{step.text}
						</span>
					</li>
				))}
			</ul>
		</section>
	);
}

/** Where the timeline leaves provider history out. At a gap the view can
 * page, it offers that history, which loads in right below it. */
function HistoryBoundaryRow({ itemId }: { itemId: string }) {
	const gap = useProviderHistoryGap(itemId);
	if (!gap || gap.state.unavailable) {
		return <CenteredNotice>{t("agents.chat.historyBoundary")}</CenteredNotice>;
	}
	const { loading, failed } = gap.state;
	return (
		<div className="flex w-full flex-col items-center gap-1">
			<Button
				type="button"
				variant="ghost"
				size="xs"
				disabled={loading}
				aria-busy={loading}
				onClick={() => void gap.load().catch(() => {})}
			>
				{loading
					? t("agents.chat.loadingEarlierHistory")
					: t("agents.chat.loadEarlierHistory")}
			</Button>
			{failed && (
				<ErrorText className="text-center">
					{t("agents.chat.historyBoundary")}
				</ErrorText>
			)}
		</div>
	);
}

function TimelineRow({
	projected,
	dimmed = false,
	queued = false,
	unconfirmed = false,
}: {
	projected: AgentChatProjectedRow;
	dimmed?: boolean;
	/** A person's message its agent has not taken up yet. */
	queued?: boolean;
	/** Dure's word that a delivery could not be confirmed stands under this
	 * row (`joinUnconfirmedDeliveries`). */
	unconfirmed?: boolean;
}) {
	const { body } = projected.timeline.item;
	switch (body.type) {
		case "message": {
			if (body.role === "assistant") {
				return (
					<div className="w-full">
						<ChatMarkdown markdown={body.markdown} />
					</div>
				);
			}
			const bubble = (
				<UserBubble
					markdown={body.markdown}
					images={body.images}
					dimmed={dimmed}
					queued={queued}
				/>
			);
			if (!unconfirmed) return bubble;
			return (
				<div>
					{bubble}
					<ChatDeliveryUnconfirmed
						clientMessageId={projected.timeline.item.clientMessageId}
					/>
				</div>
			);
		}
		case "goal_continuation":
			return (
				<ChatDisclosure
					disclosureKey={`goal:${projected.key}`}
					className="text-muted-foreground"
				>
					<summary className="cursor-pointer select-none">
						{t("agents.chat.goal.continuing")}
					</summary>
					<p
						data-selectable
						lang={messageLang(body.objective)}
						className="mt-1 whitespace-pre-wrap break-words"
					>
						{body.objective}
					</p>
				</ChatDisclosure>
			);
		case "inbox_wake":
			return (
				<ChatInboxWake
					agentId={body.agentId}
					wake={body}
					rowKey={projected.key}
				/>
			);
		case "conversation_summary":
			return (
				<ChatConversationSummary
					summary={body}
					recordedAtMs={projected.timeline.item.createdAtMs}
					rowKey={projected.key}
				/>
			);
		case "notice":
			return (
				<ChatNotice
					notice={body.notice}
					markdown={body.markdown}
					rowKey={projected.key}
				/>
			);
		case "queued_input":
			// The projection makes no block of one. One whose text is known
			// waits after the conversation (`splitWaitingInputs`); a Chat
			// session's queue is the composer's.
			return null;
		case "pending_answer":
			return <AnsweredRequestRow body={body} />;
		case "reasoning":
			return (
				<ChatDisclosure
					disclosureKey={`reasoning:${projected.key}`}
					className="w-fit max-w-full text-[0.92em]"
				>
					<summary className="cursor-pointer text-muted-foreground select-none hover:text-foreground/75">
						{t("agents.chat.reasoning")}
					</summary>
					<p
						data-selectable
						lang={messageLang(body.text)}
						className="mt-1 border-l border-glass-hairline pl-3 break-words whitespace-pre-wrap text-muted-foreground"
					>
						{body.text}
					</p>
				</ChatDisclosure>
			);
		case "tool":
			return <ChatToolBurst rows={[projected]} shimmerToolKey={null} />;
		case "tool_input":
			return (
				<div className="w-full">
					<CodeBlock maxHeightClass="max-h-56">{body.jsonText}</CodeBlock>
				</div>
			);
		case "plan":
			return <PlanRow body={body} rowKey={projected.key} />;
		case "error":
			// No bubble on the page to stand under: it says so alone.
			if (unconfirmed) return <ChatDeliveryUnconfirmed />;
			return (
				<ChatAlert>
					<span data-selectable>{resolveText(turnErrorDetail(body))}</span>
				</ChatAlert>
			);
		case "history_boundary":
			return <HistoryBoundaryRow itemId={projected.timeline.item.itemId} />;
		case "provider_evidence": {
			const result = readCloudResult(body);
			if (result) return <ChatCloudResult result={result} rowKey={projected.key} />;
			const waiting = readCloudChangesWaiting(body);
			if (waiting)
				return (
					<ChatCloudChanges
						waiting={waiting}
						itemId={projected.timeline.item.itemId}
						rowKey={projected.key}
					/>
				);
			const request = readCloudPushRequest(body);
			if (request) return <ChatCloudPushRequest request={request} />;
			const skipped = readSkippedHooks(body);
			return skipped ? (
				<ChatSkippedHooks skipped={skipped} rowKey={projected.key} />
			) : null;
		}
		case "lifecycle": {
			// Nothing here needs the person: the message shows where it waits
			// or runs, below this row.
			if (projected.queuedAgain) {
				return (
					<CenteredNotice>
						{t(
							projected.queuedAgain > 1
								? "agents.chat.messageQueuedAgainMany"
								: "agents.chat.messageQueuedAgainOne",
						)}
					</CenteredNotice>
				);
			}
			const lost = cloudContactLost(body);
			if (lost) {
				return (
					<ChatSystemRow
						icon={Info}
						disclosureKey={`cloud-contact-lost:${projected.key}`}
						wraps
						line={
							<span className="min-w-0 break-words">
								{t("agents.chat.cloudContactLost.said")}
								<span
									data-selectable
									lang={lost.causeCode ? undefined : messageLang(lost.cause)}
									className="mt-0.5 block text-[0.92em]"
								>
									{lost.causeCode ? t(`agents.chat.cloudContactLost.cause.${lost.causeCode}`) : lost.cause}
								</span>
								<span className="mt-0.5 block">
									{t(
										projected.lostAnswer === "arrived"
											? "agents.chat.cloudContactLost.answered"
											: lost.followed && !projected.lostAnswer
												? "agents.chat.cloudContactLost.followed"
												: lost.resumable
													? "agents.chat.cloudContactLost.check"
													: "agents.chat.cloudContactLost.startNew",
									)}
								</span>
							</span>
						}
					/>
				);
			}
			const lifecycle = presentLifecycleRow(body.state, body.detail);
			if (lifecycle.kind === "hidden") return null;
			// A shared reason token reads as words; anything else stays verbatim
			// so an operator never loses the one fact they need.
			const reason =
				body.state === "turn_failed"
					? parseTurnFailureReason(body.detail)
					: undefined;
			const failure = reason && presentTurnFailure(reason);
			return (
				<CenteredNotice>
					<span className={failure?.atLimit ? "text-status-warn" : lifecycle.failed ? "text-destructive" : undefined}>
						{failure ? t(failure.copy) : lifecycleLabel(body)}
					</span>
					{!reason && lifecycle.detail && (
						<span
							data-selectable
							title={body.state === "session_exited" ? lifecycle.detail : undefined}
						>
							{body.state === "session_exited"
								? sessionExitDetail(
										lifecycle.detail,
										sessionHeldUntil(
											lifecycle.detail,
											projected.timeline.item.createdAtMs,
										),
									)
								: lifecycle.detail}
						</span>
					)}
				</CenteredNotice>
			);
		}
	}
}

/** The transcript's vertical rhythm, the same on every surface that shows
 * one: the rows of a turn, and a run of queued messages, sit a row apart, and
 * a turn, or a block outside any turn, ends with the turn separation
 * (`agentChatTimelineItems` says which). */
const TRANSCRIPT_GAP = {
	row: "pb-2 @2xl/chat:pb-2.5",
	turn: "pb-chat-turn",
} as const;

/** Whose missing cloud step the conversation asks for (`useCloudStepOwner`). None
 * on a surface that can't ask, or once the cloud has the task: a later failure
 * isn't about its start. */
export const ChatCloudStepOwner = createContext<string | null>(null);

// A completed turn is the norm and stays quiet: the footer shows a real
// worked-for duration when the turn ran a minute or longer, and a failed or
// canceled outcome; success is never announced. A failure leads with Dure's
// sentence and keeps the provider's own words muted on a line of their own
// beneath it. The copy action appears on
// hover or keyboard focus, after any words, so the words stay aligned with
// the turn's text. With nothing else to show, the footer takes no row: it
// overlays the turn separation below the turn's last row, so revealing the
// action never moves the transcript.
function TurnFooter({
	turn,
	actionable,
}: {
	turn: AgentChatTurnBlock;
	/** Whether this turn's failure is the store's latest, which alone offers
	 * what to do next. */
	actionable: boolean;
}) {
	const failed = turn.state === "failed" ? turn.failure : undefined;
	const move = useChatRecoveryMove(failed?.itemId);
	const latest = useLatestTurnFailure(failed);
	const failure = actionable ? latest : failed;
	const step = useCloudStep(
		useContext(ChatCloudStepOwner),
		actionable ? failure?.asks : undefined,
	);
	if (turn.state === "active") return null;
	// The row after a turn Dure lost contact with says all there is to say.
	const outcome =
		turn.state === "completed" || turn.state === "contact_lost"
			? null
			: turn.state;
	const worked =
		turn.workedMs !== null && turn.workedMs >= 60_000
			? formatWorkedDuration(turn.workedMs)
			: null;
	const facts = outcome !== null || worked !== null;
	if (!facts && !turn.assistantMarkdown) return null;
	if (step && failure?.asks) {
		// An agent the cloud never started can't move to another account.
		const recoveries = failure.recoveries.filter((kind) => kind !== "switch_account");
		return (
			<div
				data-agent-turn-footer
				className="flex items-start gap-1.5 text-[0.92em] text-muted-foreground not-first:mt-2 @2xl/chat:not-first:mt-2.5"
			>
				<Cloud aria-hidden="true" className="h-[1lh] w-3.5 shrink-0 text-status-warn" />
				<div className="min-w-0">
					<p data-selectable className="break-words text-pretty">
						{t(failure.asks)}
					</p>
					<ChatTurnFailureActions failure={{ ...failure, recoveries }}>
						<Button
							type="button"
							size="xs"
							variant="outline"
							wrap
							className={CHAT_QUIET_ACTION}
							onClick={step.notNow}
						>
							{t("agents.chat.cloudQuestion.notNow")}
						</Button>
					</ChatTurnFailureActions>
				</div>
			</div>
		);
	}
	return (
		<div
			data-agent-turn-footer
			className={`flex flex-wrap items-center gap-x-1.5 text-[0.85em] text-muted-foreground ${
				facts
					? "not-first:mt-2 @2xl/chat:not-first:mt-2.5"
					: "absolute bottom-0 left-0 h-chat-turn"
			}`}
		>
			{worked && (
				<span>{t("agents.chat.workedFor", { duration: worked })}</span>
			)}
			{outcome && (
				<span
					className={
						failure?.atLimit
							? "text-status-warn"
							: turn.state === "failed"
								? "text-destructive"
								: undefined
					}
				>
					{failure
						? t(failure.copy, failure.vars)
						: t(`agents.chat.lifecycle.turn_${outcome}`)}
				</span>
			)}
			{turn.assistantMarkdown && (
				<IconButton
					title={t("agents.chat.copyResponse")}
					className="size-5 opacity-0 transition-opacity duration-150 group-hover/turn:opacity-100 focus-visible:opacity-100"
					onClick={() => void copyTextToClipboard(turn.assistantMarkdown)}
				>
					<Copy aria-hidden="true" />
				</IconButton>
			)}
			{failure && <TurnFailureDetailLine failure={failure} className="text-muted-foreground/80" />}
			{move && (
				<span data-recovery-move className="mt-0.5 basis-full">
					{recoveryMoveText(move)}
				</span>
			)}
			{actionable && failure && (
				<ChatTurnFailureActions failure={failure} />
			)}
		</div>
	);
}

function rowAnchors(rows: readonly AgentChatProjectedRow[]): string {
	return rows.flatMap((row) => row.revision.split("|")).join(" ");
}

function isUserMessageRow(row: AgentChatProjectedRow): boolean {
	const { body } = row.timeline.item;
	return body.type === "message" && body.role === "user";
}

const TimelineHistoryItem = memo(function TimelineHistoryItem({
	item,
	lastUserKey,
	unconfirmed,
	shimmerTarget,
	heldPrompts,
	actionableFailureItemId,
}: {
	item: AgentChatTimelineItem;
	lastUserKey: string | null;
	unconfirmed: ReadonlySet<string>;
	shimmerTarget: AgentChatTranscriptTailFacts["activeTurnRunningTool"];
	/** The running turn's prompts its agent has not taken up yet
	 * (`waitingPrompts`). */
	heldPrompts: ReadonlySet<string>;
	/** The store's latest failure while no turn runs: the one failed turn
	 * that offers what to do next. */
	actionableFailureItemId: string | null;
}) {
	const { segment, turn, closesTurn, gap } = item;
	return (
		<div
			data-agent-chat-row-anchors={
				segment &&
				rowAnchors(segment.kind === "tools" ? segment.rows : [segment.row])
			}
			className={`w-full ${TRANSCRIPT_GAP[gap]} ${
				closesTurn ? "group/turn relative" : ""
			}`}
		>
			{segment?.kind === "tools" && (
				<ChatToolBurst
					rows={segment.rows}
					shimmerToolKey={
						turn &&
						shimmerTarget?.turnId === turn.turnId &&
						shimmerTarget.clientMessageId === turn.clientMessageId
							? shimmerTarget.toolKey
							: null
					}
				/>
			)}
			{segment?.kind === "single" && (
				<TimelineRow
					projected={segment.row}
					dimmed={
						isUserMessageRow(segment.row) && segment.row.key !== lastUserKey
					}
					queued={
						isUserMessageRow(segment.row) &&
						heldPrompts.has(segment.row.timeline.item.clientMessageId ?? "")
					}
					unconfirmed={unconfirmed.has(segment.row.key)}
				/>
			)}
			{closesTurn && turn && (
				<TurnFooter
					turn={turn}
					actionable={
						turn.failure !== undefined &&
						turn.failure.itemId === actionableFailureItemId
					}
				/>
			)}
		</div>
	);
});

export const TranscriptContents = memo(function TranscriptContents({
	page,
	active = false,
	shimmerTurn,
	loadingOlder,
	olderHistoryError,
	onLoadOlder,
	renderPending,
}: {
	page: AgentTimelinePageV1;
	active?: boolean;
	shimmerTurn?: AgentChatActiveTurnV1;
	loadingOlder: boolean;
	olderHistoryError?: string;
	onLoadOlder: () => Promise<void>;
	renderPending?: (request: AgentPendingRequestV1) => ReactNode;
}) {
	const compaction = useChatCompaction(page.binding);
	const { rows, waiting } = useMemo(
		() => splitWaitingInputs(page.rows),
		[page.rows],
	);
	const filesHost = useMessageFilesHost();
	const pictures = useMemo(
		() => conversationPictures(rows, waiting, filesHost),
		[rows, waiting, filesHost],
	);
	const { blocks: transcript, under: unconfirmed } = useMemo(
		() =>
			joinUnconfirmedDeliveries(
				projectAgentChatTranscript(rows, page.queuedInputs?.inputs),
				page.place,
			),
		[rows, page.queuedInputs?.inputs, page.place],
	);
	const heldPrompts = useMemo(
		() => waitingPrompts({ rows: page.rows, activeTurn: page.activeTurn }),
		[page.rows, page.activeTurn],
	);
	const actionableFailureItemId = page.activeTurn
		? null
		: (page.latestFailure?.itemId ?? null);
	const shimmerTurnId = shimmerTurn?.turnId;
	const shimmerTurnClientMessageId = shimmerTurn?.clientMessageId;
	const { lastUserKey, activeTurnRunningTool, liveSinceMs } = useMemo(
		() =>
			transcriptTailFacts(
				transcript,
				shimmerTurnId && shimmerTurnClientMessageId
					? {
							turnId: shimmerTurnId,
							clientMessageId: shimmerTurnClientMessageId,
						}
					: undefined,
			),
		[shimmerTurnClientMessageId, shimmerTurnId, transcript],
	);
	// Keep the historical React elements stable during live-text-only updates.
	const history = useMemo<ChatTimelineContent[]>(
		() =>
			agentChatTimelineItems(transcript).map((item) => ({
				key: `history:${item.key}`,
				content: (
					<TimelineHistoryItem
						item={item}
						lastUserKey={lastUserKey}
						unconfirmed={unconfirmed}
						shimmerTarget={activeTurnRunningTool}
						heldPrompts={heldPrompts}
						actionableFailureItemId={actionableFailureItemId}
					/>
				),
			})),
		[
			transcript,
			lastUserKey,
			unconfirmed,
			activeTurnRunningTool,
			heldPrompts,
			actionableFailureItemId,
		],
	);
	const items: ChatTimelineContent[] = [];
	let header: ReactNode;
	if (page.hasMore || olderHistoryError) {
		header = (
			<div
				className={`flex flex-col items-center gap-1 ${TRANSCRIPT_GAP.turn}`}
			>
				{page.hasMore && (
					<Button
						type="button"
						variant="ghost"
						size="xs"
						disabled={loadingOlder}
						aria-busy={loadingOlder}
						onClick={() => void onLoadOlder().catch(() => {})}
					>
						{loadingOlder
							? t("agents.chat.loadingEarlierHistory")
							: t("agents.chat.loadEarlierHistory")}
					</Button>
				)}
				<ErrorText className="text-center">{olderHistoryError}</ErrorText>
			</div>
		);
	}
	items.push(...history);
	// Hooks that don't run are no conversation yet; a message that waits is.
	const untouched =
		!page.queuedInputs?.inputs.length &&
		transcript.every(
			(block) =>
				block.kind === "row" &&
				block.row.timeline.item.body.type === "provider_evidence",
		);
	if (untouched && page.liveText.length === 0) {
		items.push({
			key: "empty",
			content: <EmptyHint>{t("agents.chat.empty")}</EmptyHint>,
		});
	}
	for (const head of page.liveText) {
		items.push({
			key: `live:${head.streamId}`,
			content: (
				<div className={`w-full ${TRANSCRIPT_GAP.row}`}>
					{head.kind === "assistant" ? (
						<ChatMarkdown
							key={JSON.stringify([
								page.binding.interactionSessionId,
								page.binding.timelineEpoch,
								page.binding.runtime.runtimeGeneration,
								page.binding.runtime.providerEpoch,
								head.streamId,
							])}
							markdown={head.text}
							streaming={active}
						/>
					) : (
						<span
							data-selectable
							lang={messageLang(head.text)}
							className="break-words whitespace-pre-wrap text-muted-foreground"
						>
							{head.text}
						</span>
					)}
				</div>
			),
		});
	}
	for (const pending of page.pendingRequests) {
		items.push({
			key: `pending:${pending.request.requestId}`,
			keepMounted: true,
			content: (
				<div className={TRANSCRIPT_GAP.row}>
					{renderPending?.(pending) ?? (
						<CodeBlock maxHeightClass="max-h-64">
							{opaqueJsonText(pending.request.payload)}
						</CodeBlock>
					)}
				</div>
			),
		});
	}
	if (active || compaction) {
		items.push({
			key: "active",
			content: (
				// Until its agent takes the turn's prompt up, the turn's queued
				// message says so and nothing here claims a response.
				<ChatRespondingLine
					responding={
						shimmerTurn !== undefined &&
						activeTurnRunningTool === null &&
						!heldPrompts.has(shimmerTurn.clientMessageId)
					}
					compacting={compaction !== undefined}
					sinceMs={compaction?.sinceMs ?? liveSinceMs}
				/>
			),
		});
	}
	for (const [index, input] of waiting.entries()) {
		const gap = index < waiting.length - 1 ? "row" : "turn";
		items.push({
			key: `waiting:${input.key}`,
			content: (
				<div className={`w-full ${TRANSCRIPT_GAP[gap]}`}>
					<UserBubble
						markdown={input.markdown}
						queued
						followsQueued={index > 0}
					/>
				</div>
			),
		});
	}
	// Pending cards and the active indicator have stable keys after incoming
	// messages. Advance the end marker so the timeline, which follows its last
	// row, sees that change.
	items.push({
		key: `end:${page.finalCursor.sequence}:${items.length}`,
		content: null,
	});
	return (
		<CompactionCaption.Provider value={compaction?.caption}>
			<MessagePictures pictures={pictures}>
				<AgentChatVirtualTimeline
					key={JSON.stringify([
						page.binding.interactionSessionId,
						page.binding.timelineEpoch,
					])}
					header={header}
					items={items}
				/>
			</MessagePictures>
		</CompactionCaption.Provider>
	);
});
