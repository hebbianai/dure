import { Copy, CornerUpLeft, X, Zap } from "lucide-react";
import {
	Component,
	createRef,
	type ReactNode,
	type RefObject,
	useId,
	useLayoutEffect,
	useMemo,
	useRef,
	useState,
} from "react";
import { ChatComposerAttachments } from "@/components/agents/chat/ChatAttachments";
import { NoticeLine, QueuedNotice } from "@/components/agents/chat/ChatNotice";
import { useAgentChatDraft } from "@/components/agents/chat/useAgentChatDraft";
import { useHeldFor } from "@/components/agents/chat/useHeldFor";
import { useChatCompaction, useQuietProgressNowMs } from "@/components/team/useAgentNow";
import { Button } from "@/components/ui/button";
import { DisclosureChevron } from "@/components/ui/disclosure-chevron";
import { IconButton } from "@/components/ui/icon-button";
import { ToolbarControl } from "@/components/ui/toolbar-control";
import { Titled } from "@/components/ui/tooltip";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import { EMPTY_CHAT_DRAFT } from "@/lib/agents/chat/agentChatDraftStoreSlice";
import { composerQueue } from "@/lib/agents/chat/composerQueue";
import { chatDraftIsEmpty, handedOverDraftText, workDraftFiles } from "@/lib/agents/chat/workMessageDraft";
import { QUEUED_WITHOUT_TURN_MS, queuedUntilRunning } from "@/lib/agents/chat/queuedUntilRunning";
import { restedFor } from "@/lib/agents/restedFor";
import { t } from "@/lib/i18n";
import { copyTextToClipboard, showCopyFailure } from "@/lib/platform/clipboardWrite";
import { compactDuration } from "@/lib/ui/moment";
import { rememberRowPosition } from "@/lib/ui/rememberRowPosition";

function QueueSummary({
	count,
	since,
}: {
	count: string;
	since?: number;
}) {
	const now = useQuietProgressNowMs(since !== undefined);
	if (since === undefined || since > now) return t("agents.chat.queuedWaiting", { count });
	const duration = compactDuration(
		restedFor(since, now) ?? [[Math.floor((now - since) / 1000), "second"]],
	);
	return t("agents.chat.queuedWaitingFor", { count, duration });
}

type QueueListProps = {
	labelId?: string;
	rows: ReturnType<typeof composerQueue>["rows"];
	children: ReactNode;
};

// React takes this snapshot before removing any rows. Restore it during
// layout, before paint, without measuring on every scroll or keystroke.
class QueueList extends Component<QueueListProps> {
	private list = createRef<HTMLDivElement>();

	getSnapshotBeforeUpdate(previous: QueueListProps) {
		const list = this.list.current;
		if (previous.rows === this.props.rows || !list || list.scrollTop <= 0) return null;
		return rememberRowPosition(list);
	}

	componentDidUpdate(
		_previous: QueueListProps,
		_state: unknown,
		restore: ReturnType<typeof rememberRowPosition> | null,
	) {
		restore?.();
	}

	render() {
		const { labelId, children } = this.props;
		return (
			<div
				ref={this.list}
				role={labelId ? "region" : undefined}
				aria-labelledby={labelId}
				tabIndex={labelId ? 0 : undefined}
				className={labelId
					? "flex max-h-28 flex-col gap-1 overflow-y-auto overscroll-contain [overflow-anchor:none] rounded-sm focus-visible:ring-2 focus-visible:ring-ring/50 [&>*]:shrink-0"
					: "contents"}
			>
				{children}
			</div>
		);
	}
}

function MoreQueuedMessages({ session }: { session: AgentChatSessionView }) {
	if (session.queuedMoreAfter == null) return null;
	return (
		<Button
			type="button"
			size="xs"
			variant="ghost"
			disabled={session.loadingQueued}
			onClick={() => void session.loadMoreQueued().catch(() => {})}
		>
			{t("agents.chat.queuedMore")}
		</Button>
	);
}

function UnsentInput({ children, copy, discard, remove }: {
	children: ReactNode;
	copy?: () => void;
	discard: string;
	remove?: () => void;
}) {
	return (
		<div className="flex items-start gap-1">
			<div data-selectable className="min-w-0 flex-1 whitespace-pre-wrap break-words">{children}</div>
			{copy && (
				<IconButton title={t("common.copy")} onClick={copy}>
					<Copy aria-hidden="true" />
				</IconButton>
			)}
			<IconButton title={discard} disabled={!remove} onClick={remove}>
				<X aria-hidden="true" />
			</IconButton>
		</div>
	);
}

/** The conversation moved. Its old queue and draft stay here, without a
 * composer that could send them. Only a copy reads the full queued input. */
export function UnsentChatInputs({ session }: { session: AgentChatSessionView }) {
	const labelId = useId();
	const { draft, moving, updateDraft } = useAgentChatDraft(session.draftIdentity);
	const { rows } = composerQueue(session.queuedMessages, session.pendingQueueEdits);
	const hasDraft = !chatDraftIsEmpty(draft);
	if (!hasDraft && !rows.length) return null;
	const draftText = handedOverDraftText(draft);
	const copyQueued = async (id: string) => {
		try {
			const input = await session.readQueuedMessage?.(id);
			if (input) await copyTextToClipboard(input);
			else showCopyFailure();
		} catch {
			showCopyFailure();
		}
	};
	return (
		<div className="flex flex-col gap-1 px-1 pt-0.5 text-[0.92em] text-muted-foreground">
			<span id={labelId}>{t("agents.chat.unsent")}</span>
			<QueueList labelId={labelId} rows={rows}>
				{hasDraft && (
					<UnsentInput
						copy={draftText ? () => void copyTextToClipboard(draftText) : undefined}
						discard={t("agents.chat.discardDraft")}
						remove={moving ? undefined : () => updateDraft((current) => current === draft ? EMPTY_CHAT_DRAFT : current)}
					>
						{draft.text}
						<ChatComposerAttachments attachments={[...workDraftFiles(draft), ...draft.attachments]} />
					</UnsentInput>
				)}
				{rows.map(({ clientMessageId, preview, notice }) => (
					<UnsentInput
						key={clientMessageId}
						copy={() => void copyQueued(clientMessageId)}
						discard={t("agents.chat.queuedRemove")}
						remove={session.sending ? undefined : () => void session.dequeueMessage(clientMessageId).catch(() => {})}
					>
						{notice && (notice.kind === "child_results" || notice.kind === "remote_message")
							? <NoticeLine notice={notice} markdown={preview} />
							: preview}
					</UnsentInput>
				))}
				<MoreQueuedMessages session={session} />
			</QueueList>
		</div>
	);
}

export function ChatComposerQueue({
	session,
	editQueuedMessage,
	inputRef,
	canInterrupt,
	runtimeRepair,
	providerExit,
}: {
	session: AgentChatSessionView;
	editQueuedMessage(id: string): void;
	inputRef: RefObject<HTMLTextAreaElement | null>;
	canInterrupt: boolean;
	runtimeRepair: boolean;
	providerExit: boolean;
}) {
	const queuedWithoutTurn = useHeldFor(
		!session.activeTurn && session.queuedMessages.length > 0,
		QUEUED_WITHOUT_TURN_MS,
	);
	const compaction = useChatCompaction(session.draftIdentity);
	const queuedHint = queuedUntilRunning({
		runtimeRepair,
		providerExit,
		queuedWithoutTurn: queuedWithoutTurn && !compaction,
	})
		? t("agents.chat.queuedUntilRunning")
		: compaction?.caption ?? t("agents.chat.queuedHint");
	const [open, setOpen] = useState(false);
	const line = useRef<HTMLButtonElement>(null);
	const focused = useRef<HTMLElement | null>(null);
	const labelId = useId();
	const { queuedMessages, pendingQueueEdits, page } = session;
	const { rows, collapsible, since } = useMemo(
		() => composerQueue(queuedMessages, pendingQueueEdits, page?.rows),
		[queuedMessages, pendingQueueEdits, page?.rows],
	);
	const closed = collapsible && !open;
	const visibleRows = closed ? rows.filter((row) => row.notice) : rows;

	// A live update can remove the focused action, the summary or the entire
	// queue. Leave surviving controls and focus outside this queue alone.
	useLayoutEffect(() => {
		const previous = focused.current;
		if (!previous || previous.isConnected) return;
		focused.current = null;
		if (document.activeElement === document.body) {
			(line.current ?? inputRef.current)?.focus({ preventScroll: true });
		}
	});

	if (!rows.length) return null;
	return (
		<div
			className="flex flex-col gap-1 border-b border-glass-hairline px-1 pt-0.5 pb-1.5"
			onFocusCapture={(event) => { focused.current = event.target; }}
			onBlurCapture={() => { focused.current = null; }}
			onKeyDownCapture={(event) => {
				if (!collapsible || event.key !== "Escape") return;
				event.preventDefault();
				event.stopPropagation();
				setOpen(false);
				line.current?.focus({ preventScroll: true });
			}}
		>
			{collapsible && (
				<Button
					ref={line}
					id={labelId}
					data-slot="queue-summary"
					type="button"
					variant="ghost"
					size="xs"
					wrap
					className="min-w-0 justify-start px-1 font-normal"
					aria-expanded={open}
					onClick={() => setOpen(!open)}
				>
					<DisclosureChevron open={open} />
					<span className="text-balance">
						<QueueSummary
							count={session.queuedMoreAfter == null ? String(rows.length) : `${rows.length}+`}
							since={since}
						/>
					</span>
				</Button>
			)}
			{/* Retire the focusable region when switching to inline rows.
			    Removing tabIndex alone can strand focus on the page. */}
			{visibleRows.length > 0 && (
				<QueueList
					key={collapsible ? "scroll" : "inline"}
					labelId={collapsible ? labelId : undefined}
					rows={rows}
				>
					{visibleRows.map((input) =>
						input.notice ? (
							<QueuedNotice
								key={input.clientMessageId}
								notice={input.notice}
								preview={input.preview}
								onDismiss={() =>
									void session
										.dequeueMessage(input.clientMessageId)
										.catch(() => {})
								}
							/>
						) : (
							<div
								key={input.clientMessageId}
								className="group/queued flex items-baseline gap-1.5 text-[0.92em]"
							>
								<span
									data-selectable
									className="min-w-0 flex-1 truncate text-muted-foreground"
								>
									{input.preview}
								</span>
								{input.pending && (
									<span className="shrink-0 text-muted-foreground">
										{t("agents.chat.queuedEditPending")}
									</span>
								)}
								<IconButton
									title={t("agents.chat.queuedEdit")}
									className="size-5 opacity-0 group-hover/queued:opacity-100 focus-visible:opacity-100"
									onClick={() => editQueuedMessage(input.clientMessageId)}
								>
									<CornerUpLeft aria-hidden="true" />
								</IconButton>
								<IconButton
									title={t("agents.chat.queuedRemove")}
									className="size-5 opacity-0 group-hover/queued:opacity-100 focus-visible:opacity-100"
									onClick={() =>
										void session
											.dequeueMessage(input.clientMessageId)
											.catch(() => {})
									}
								>
									<X aria-hidden="true" />
								</IconButton>
							</div>
						),
					)}
					{!closed && <MoreQueuedMessages session={session} />}
				</QueueList>
			)}
			{/* The action is an icon control (owner call 2026-08-31 —
			    a sentence-long button dominated the row); its fast
			    tooltip carries the full "interrupt and send now"
			    label, and the hint keeps truncating first. */}
			{session.queuedMessages.length > 0 && (
				<span className="flex items-center justify-between gap-2 text-[0.77em] text-muted-foreground/80">
					<Titled title={queuedHint}>
						<span className={compaction ? "min-w-0 flex-1 break-words" : "min-w-0 flex-1 truncate"}>
							{queuedHint}
						</span>
					</Titled>
					{canInterrupt && session.activeTurn && (
						<ToolbarControl
							label={t("agents.chat.queuedInterruptSend")}
							icon={
								<Zap aria-hidden="true" className="size-3.5 shrink-0" />
							}
							className="shrink-0"
							disabled={session.interrupting}
							onClick={() => void session.interrupt().catch(() => {})}
						/>
					)}
				</span>
			)}
		</div>
	);
}
