import { Copy } from "lucide-react";
import { memo, type ReactNode, useCallback, useMemo } from "react";
import { AgentChatVirtualTimeline, type ChatTimelineContent } from "@/components/agents/chat/AgentChatVirtualTimeline";
import { AnsweredRequestRow } from "@/components/agents/chat/AnsweredRequestRow";
import { ChatConversationSummary } from "@/components/agents/chat/ChatConversationSummary";
import { ChatDisclosure } from "@/components/agents/chat/ChatDisclosure";
import { ChatInboxWake } from "@/components/agents/chat/ChatInboxWake";
import { ChatRespondingLine } from "@/components/agents/chat/ChatRespondingLine";
import { ChatNotice } from "@/components/agents/chat/ChatNotice";
import { ChatMessageFiles } from "@/components/agents/chat/ChatAttachments";
import { ChatSkippedHooks } from "@/components/agents/chat/ChatSkippedHooks";
import { ChatMessageImages, viewedPicture } from "@/components/agents/chat/ChatMessageImages";
import { MessagePictures, type ViewedPicture } from "@/components/agents/chat/MessagePictures";
import { ChatMarkdown } from "@/components/agents/chat/ChatMarkdown";
import { ChatToolBurst } from "@/components/agents/chat/ChatToolBurst";
import { useProviderHistoryGap } from "@/components/agents/chat/ProviderHistoryGapContext";
import { useMessageFilesHost } from "@/components/agents/chat/ChatAttachmentTargetContext";
import { CodeBlock } from "@/components/common/CodeBlock";
import { EmptyHint } from "@/components/common/StatusBlocks";
import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import { Button } from "@/components/ui/button";
import { ChatTurnFailureActions, recoveryMoveText, useChatRecoveryMove } from "@/components/agents/chat/ChatTurnFailureActions";
import { ErrorText } from "@/components/ui/error-text";
import { IconButton } from "@/components/ui/icon-button";
import { type DureSendHeader, splitDureSendHeader } from "@/lib/agents/dureSendHeader";
import { type AgentChatActiveTurnV1, type AgentChatProjectedRow, type AgentChatTranscriptTailFacts, type AgentChatTurnBlock, projectAgentChatTranscript, splitWaitingInputs, transcriptTailFacts } from "@/lib/agents/chat/agentChatProjection";
import { type AgentChatTimelineItem, agentChatTimelineItems } from "@/lib/agents/chat/agentChatTimelineItems";
import { type ChatMessageTarget, chatTimelineItemKeyForMessage } from "@/lib/agents/chat/chatMessageJump";
import type { AgentPendingRequestV1, AgentTimelineItemBodyV1, AgentTimelinePageV1 } from "@/lib/agents/chat/agentConversationContract";
import type { AgentTimelineRowV1, MessageImageV1 } from "@/lib/agents/chat/agentConversationTypes";
import { formatWorkedDuration, opaqueJsonText } from "@/lib/agents/chat/chatFormat";
import { presentLifecycleRow, sessionExitDetail, sessionHeldUntil } from "@/lib/agents/chat/lifecycleRowPresentation";
import { readSkippedHooks } from "@/lib/agents/chat/skippedHooks";
import { readMessageImage } from "@/lib/agents/chat/messageImageReads";
import { type PresentedMessageImage, presentUserMessage } from "@/lib/agents/chat/messageImages";
import { type PlanStepState, presentPlan } from "@/lib/agents/chat/planPresentation";
import { parseTurnFailureReason, presentTurnFailure } from "@/lib/agents/chat/turnFailureReason";
import { messageLang, t } from "@/lib/i18n";
import { copyTextToClipboard } from "@/lib/platform/clipboardWrite";
import { waitingPrompts } from "../../../../cli/lib/contracts/agent-prompt-take-up.mjs";

/** Marks input that arrived through `dure send`, apart from what the person
 * typed. The header is in-band text, so this is a reading aid, not proof of
 * who sent it; text without a header stays unmarked either way. */
function DureSendCaption({
	header,
	className = "",
}: {
	header: DureSendHeader;
	className?: string;
}) {
	const sender = header.agentName
		? t("agents.chat.dureSend.fromAgent", { name: header.agentName })
		: t("agents.chat.dureSend.unregistered");
	return (
		<span
			data-dure-send
			title={t("agents.chat.dureSend.hint")}
			className={`mb-1 block text-[0.85em] text-muted-foreground ${className}`}
		>
			{header.label
				? t("agents.chat.dureSend.label", { sender, label: header.label })
				: sender}
		</span>
	);
}

const readAgentMessageImage = (image: PresentedMessageImage) =>
	readMessageImage(image.source);

/** A person's message as its bubble shows it: a `dure send` header apart,
 * the rest with its images. */
function presentBubble(
	markdown: string,
	images: readonly MessageImageV1[] | undefined,
	filesHost: string | undefined,
) {
	const sent = splitDureSendHeader(markdown);
	return { sent, message: presentUserMessage(sent ? sent.body : markdown, images, filesHost) };
}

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

/** How a person's message sits: in a filled bubble, an outlined one while it
 * is queued, or, when it is only pictures, bare at the bubble's edge: a fill
 * around a picture adds nothing. An earlier message is quieter until the
 * pointer is on it: its fill and words, never its pictures. A queued one is
 * not settled yet, so every message still waiting keeps the queued tone. */
const USER_BUBBLE_FRAME = {
	sent: {
		shape: "rounded-lg px-3 py-1.5 text-foreground",
		fill: "bg-glass-tint-selected",
		quietFill:
			"bg-glass-tint-selected/60 group-hover/bubble:bg-glass-tint-selected",
	},
	queued: {
		shape:
			"rounded-lg px-3 py-1.5 border border-glass-hairline text-muted-foreground",
		fill: "",
		quietFill: "",
	},
	pictures: { shape: "text-foreground", fill: "", quietFill: "" },
} as const;

const QUIET_WORDS =
	"opacity-60 transition-opacity duration-150 group-hover/bubble:opacity-100";

/** A person's message. A queued one is the same shape, quieter, and says it
 * waits for the agent to take it up; the first of a run of them says so for
 * all, and the others only to a screen reader. The images it holds show as
 * thumbnails above its text, and the other files it references as chips under
 * them (`presentUserMessage`); the typed text keeps its exact whitespace. */
function UserBubble({
	markdown,
	images,
	dimmed = false,
	queued = false,
	followsQueued = false,
}: {
	markdown: string;
	images?: readonly MessageImageV1[];
	dimmed?: boolean;
	queued?: boolean;
	/** The message above it is queued too. */
	followsQueued?: boolean;
}) {
	const filesHost = useMessageFilesHost();
	const { sent, message } = useMemo(
		() => presentBubble(markdown, images, filesHost),
		[markdown, images, filesHost],
	);
	const frame = queued
		? "queued"
		: !sent &&
				!message.text &&
				message.files.length === 0 &&
				message.images.length > 0
			? "pictures"
			: "sent";
	const { shape, fill, quietFill } = USER_BUBBLE_FRAME[frame];
	const quiet = dimmed && !queued;
	const words = quiet ? QUIET_WORDS : "";
	// The bubble is a flex item so that a selection stays inside it. WebKit
	// paints the space beside selected lines out to the nearest box that
	// bounds a selection: a flex item does, a block set off by its margin
	// does not, and a flex container paints none of that space (#2858).
	return (
		<div className="flex justify-end">
			<article
				data-selectable
				data-frame={frame}
				className={`group/bubble w-fit max-w-[85%] break-words whitespace-pre-wrap transition-colors duration-150 ${shape} ${quiet ? quietFill : fill}`}
			>
				{queued && (
					<span
						className={
							followsQueued
								? "sr-only"
								: "mb-1 block text-[0.85em] text-muted-foreground"
						}
					>
						{t("agents.chat.queuedInput")}
					</span>
				)}
				{sent && <DureSendCaption header={sent} className={words} />}
				{message.images.length > 0 || message.files.length > 0 || message.imagesOnHost ? (
					<span className="flex flex-col gap-1.5">
						{message.images.length > 0 && (
							<ChatMessageImages
								images={message.images}
								read={readAgentMessageImage}
								align={frame === "pictures" ? "end" : "start"}
							/>
						)}
						{(message.files.length > 0 || message.imagesOnHost) && (
							<ChatMessageFiles files={message.files} imagesOnHost={message.imagesOnHost} align="start" />
						)}
						{message.text && (
							<span lang={messageLang(message.text)} className={words}>
								{message.text}
							</span>
						)}
					</span>
				) : (
					<span lang={messageLang(message.text)} className={words}>
						{message.text}
					</span>
				)}
			</article>
		</div>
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
		<div className="flex items-center justify-center gap-2 py-0.5 text-center text-[0.85em] text-muted-foreground">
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
}: {
	projected: AgentChatProjectedRow;
	dimmed?: boolean;
	/** A person's message its agent has not taken up yet. */
	queued?: boolean;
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
			return (
				<UserBubble
					markdown={body.markdown}
					images={body.images}
					dimmed={dimmed}
					queued={queued}
				/>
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
			// One whose text is known waits after the conversation
			// (`splitWaitingInputs`); a Chat session's queue is the composer's.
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
			return (
				<ChatAlert>
					<span data-selectable>{body.message}</span>
				</ChatAlert>
			);
		case "history_boundary":
			return <HistoryBoundaryRow itemId={projected.timeline.item.itemId} />;
		case "provider_evidence": {
			const skipped = readSkippedHooks(body);
			return skipped ? (
				<ChatSkippedHooks skipped={skipped} rowKey={projected.key} />
			) : null;
		}
		case "lifecycle": {
			const lifecycle = presentLifecycleRow(body.state, body.detail);
			if (lifecycle.kind === "hidden") return null;
			// A shared reason token reads as words; anything else stays verbatim
			// so an operator never loses the one fact they need.
			const reason =
				body.state === "turn_failed"
					? parseTurnFailureReason(body.detail)
					: undefined;
			return (
				<CenteredNotice>
					<span className={lifecycle.failed ? "text-destructive" : undefined}>
						{reason ? t(presentTurnFailure(reason).copy) : lifecycleLabel(body)}
					</span>
					{!reason && lifecycle.detail && (
						<span data-selectable>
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
	const move = useChatRecoveryMove(
		turn.state === "failed" ? turn.failure?.itemId : undefined,
	);
	if (turn.state === "active") return null;
	const exceptional = turn.state !== "completed";
	const worked =
		turn.workedMs !== null && turn.workedMs >= 60_000
			? formatWorkedDuration(turn.workedMs)
			: null;
	const facts = exceptional || worked !== null;
	if (!facts && !turn.assistantMarkdown) return null;
	const failure = turn.state === "failed" ? turn.failure : undefined;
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
			{exceptional && (
				<span
					className={turn.state === "failed" ? "text-destructive" : undefined}
				>
					{failure
						? t(failure.copy)
						: t(`agents.chat.lifecycle.turn_${turn.state}`)}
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
			{failure?.detail && (
				<span
					data-selectable
					className="mt-0.5 basis-full break-words text-muted-foreground/80"
				>
					{failure.detail}
				</span>
			)}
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
	shimmerTarget,
	heldPrompts,
	actionableFailureItemId,
	highlighted = false,
	focusHighlighted,
}: {
	item: AgentChatTimelineItem;
	lastUserKey: string | null;
	shimmerTarget: AgentChatTranscriptTailFacts["activeTurnRunningTool"];
	heldPrompts: ReadonlySet<string>;
	actionableFailureItemId: string | null;
	highlighted?: boolean;
	focusHighlighted?: (node: HTMLDivElement | null) => void;
}) {
	const { segment, turn, closesTurn, gap } = item;
	return (
		<div
			ref={highlighted ? focusHighlighted : undefined}
			tabIndex={highlighted ? -1 : undefined}
			data-highlighted={highlighted ? "true" : undefined}
			data-agent-chat-row-anchors={
				segment &&
				rowAnchors(segment.kind === "tools" ? segment.rows : [segment.row])
			}
			className={`w-full ${TRANSCRIPT_GAP[gap]} ${closesTurn ? "group/turn relative" : ""} ${
				highlighted ? "rounded-md bg-glass-tint-selected/70 outline-none transition-colors" : ""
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
	jumpTarget,
	highlightedTarget,
}: {
	page: AgentTimelinePageV1;
	active?: boolean;
	shimmerTurn?: AgentChatActiveTurnV1;
	loadingOlder: boolean;
	olderHistoryError?: string;
	onLoadOlder: () => Promise<void>;
	renderPending?: (request: AgentPendingRequestV1) => ReactNode;
	jumpTarget?: ChatMessageTarget & { readonly token: number };
	highlightedTarget?: ChatMessageTarget;
}) {
	const { rows, waiting } = useMemo(
		() => splitWaitingInputs(page.rows),
		[page.rows],
	);
	const filesHost = useMessageFilesHost();
	const pictures = useMemo(
		() => conversationPictures(rows, waiting, filesHost),
		[rows, waiting, filesHost],
	);
	const transcript = useMemo(
		() => projectAgentChatTranscript(rows, page.queuedInputs?.inputs),
		[rows, page.queuedInputs?.inputs],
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
	const timelineItems = useMemo(() => agentChatTimelineItems(transcript), [transcript]);
	const showRow = useMemo(() => {
		if (!jumpTarget) return undefined;
		const key = chatTimelineItemKeyForMessage(timelineItems, jumpTarget);
		return key ? { key, token: jumpTarget.token } : undefined;
	}, [timelineItems, jumpTarget]);
	const highlightedKey = useMemo(
		() => (highlightedTarget ? chatTimelineItemKeyForMessage(timelineItems, highlightedTarget) : undefined),
		[timelineItems, highlightedTarget],
	);
	const focusHighlighted = useCallback((node: HTMLDivElement | null) => node?.focus({ preventScroll: true }), []);
	// Keep the historical React elements stable during live-text-only updates.
	const history = useMemo<ChatTimelineContent[]>(
		() =>
			timelineItems.map((item) => {
				const key = `history:${item.key}`;
				return {
					key,
					content: (
						<TimelineHistoryItem
							item={item}
							lastUserKey={lastUserKey}
							shimmerTarget={activeTurnRunningTool}
							heldPrompts={heldPrompts}
							actionableFailureItemId={actionableFailureItemId}
							highlighted={key === highlightedKey}
							focusHighlighted={focusHighlighted}
						/>
					),
				};
			}),
		[timelineItems, lastUserKey, activeTurnRunningTool, heldPrompts, actionableFailureItemId, highlightedKey, focusHighlighted],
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
	// Hooks that don't run are no conversation yet.
	const untouched = transcript.every(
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
	if (active) {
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
					sinceMs={liveSinceMs}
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
		<MessagePictures pictures={pictures}>
			<AgentChatVirtualTimeline
				key={JSON.stringify([
					page.binding.interactionSessionId,
					page.binding.timelineEpoch,
				])}
				header={header}
				items={items}
				showRow={showRow}
			/>
		</MessagePictures>
	);
});
