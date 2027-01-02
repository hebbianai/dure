import { isQuestionPostId } from "@/lib/team/client/questionPost";
import { type ReactNode, useEffect, useMemo, useRef, useState } from "react";
import { useChatFileLinks } from "@/components/agents/chat/ChatFileLinks";
import { rightClickSelection } from "@/components/common/rightClickSelection";
import { TeamAttachments } from "@/components/team/TeamAttachments";
import { TeamAvatar } from "@/components/team/TeamAvatar";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { SuggestedReplies } from "@/components/team/TeamChoices";
import { TeamMessageContent } from "@/components/team/TeamMessageContent";
import { TeamMessageQuote } from "@/components/team/TeamMessageQuote";
import {
	EditBody,
	MessageActions,
	MessageMenu,
	NotDeliveredLines,
	Reactions,
	ThreadLine,
} from "@/components/team/TeamMessageParts";
import { TeamName } from "@/components/team/TeamName";
import { TeamInlineNotice } from "@/components/team/TeamNotice";
import { SecretCard, TeamAsk } from "@/components/team/TeamAsk";
import { TeamRefusedChanges, TeamUnsentChangeLine } from "@/components/team/TeamUnsent";
import { TeamNewerVersion, TeamVersions } from "@/components/team/TeamVersions";
import { useChannelsSelection } from "@/components/team/useChannelsSelection";
import { InlineConfirmRow } from "@/components/ui/inline-confirm";
import { t } from "@/lib/i18n";
import { messageDisplayBody } from "@/lib/team/askCard";
import { draftPlace, useComposerDrafts } from "@/lib/team/composerDrafts";
import { canSendAgain, deleteAfterRead, editGoesToAgent, sentAgainAs, visibleReceipt } from "@/lib/team/deliveryWait";
import { messageControls, NO_MESSAGE_CONTROLS } from "@/lib/team/grantedControls";
import { useChannelsView } from "@/lib/team/channelsViewStore";
import { messageQuote } from "@/lib/team/messageQuote";
import type { EarlierVersions } from "@/lib/team/messageVersions";
import { principalNames, teamPrincipalLine } from "@/lib/team/principalLine";
import {
	type ConversationKey,
	type PrincipalId,
	type TeamMessage,
	type TeamNotice,
	type TeamOutcome,
	isSentSecret,
	unnamedAuthor,
} from "@/lib/team/teamModel";
import { questionApart } from "@/lib/team/messageContent";
import { suggestedReplySeq } from "@/lib/team/suggestedReplies";
import { settle } from "@/lib/team/teamNotices";
import { clockTime } from "@/lib/ui/moment";
import type { ThreadSummary } from "@/lib/team/timelineRows";
import { workspaceLabel } from "@/lib/team/workspaceLabel";
import { ITALIC_CLASS } from "@/lib/ui/uprightItalic";
import { cn } from "@/lib/utils";

/** Where focus goes when an edit or a delete is finished: back to the
 * control that started it, or to the row once the message is gone. */
type FocusReturn = "edit" | "delete" | "takeDown" | "row";

/** A take-down tried again after one that went out unanswered finds the
 * message already gone, and the app will not sign for what it cannot see:
 * that reads as done, not as a failure. */
function alreadyTakenDown(outcome: TeamOutcome): TeamOutcome {
	return !outcome.taken && outcome.notice.reason === "not_signed"
		? { taken: false, notice: { reason: "already_taken_down" } }
		: outcome;
}

/** A message the host says was removed, as an owner's take-down leaves one:
 * its word, unverified. Where the message was, and nothing of it: no author,
 * no thread, no controls. It is the same element as the row it replaces,
 * so focus on that row stays. Never grouped, it always opens a run. */
function removedRow(rowRef: React.RefObject<HTMLElement | null>, unsettled: ReactNode) {
	return (
		<article
			ref={rowRef}
			tabIndex={-1}
			data-slot="team-message"
			data-removed=""
			aria-label={t("team.message.removed")}
			className="-mx-2 mt-3 grid grid-cols-[1.5rem_minmax(0,1fr)] gap-x-2.5 rounded-md px-2 py-0.5 outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
		>
			<p className={cn("col-start-2 m-0 text-meta text-muted-foreground", ITALIC_CLASS)}>
				{t("team.message.removed")}
			</p>
			<div className="col-start-2">{unsettled}</div>
		</article>
	);
}

/** One message in a conversation or a thread: its author line (left out
 * when it continues the same author's run), its body as the one renderer
 * reads it, then what hangs off it — files, a question, reactions, its
 * thread, deliveries an agent did not get. Its own controls show on hover
 * and only for what the host grants; a delete is confirmed in the row. What
 * the host refuses is said under the message, and a refused edit keeps its
 * text. One the host says was removed is a muted line in its place. */
export function TeamMessageRow({
	conversation,
	message,
	grouped,
	thread,
	versions,
	newer,
	asked,
	granted,
	inThread,
	onOpenThread,
}: {
	/** The conversation shown: what the message says of its own is only an
	 * id of its host's. */
	conversation: ConversationKey;
	message: TeamMessage;
	grouped: boolean;
	thread?: ThreadSummary;
	/** The versions folded under it. */
	versions?: EarlierVersions;
	/** The number of its newest version, where that is another. */
	newer?: number;
	/** The message the person went to, while its row is marked. */
	asked?: number;
	granted: readonly string[];
	inThread: boolean;
	onOpenThread(root: number, opener: HTMLElement): void;
}) {
	const { snapshot, actions } = useTeamChannels();
	const { directory, viewer } = snapshot;
	const [mode, setMode] = useState<"read" | "edit" | "confirmDelete" | "confirmTakeDown">(
		"read",
	);
	const [busy, setBusy] = useState(false);
	const [notice, setNotice] = useState<TeamNotice>();
	const rowRef = useRef<HTMLElement>(null);
	const editRef = useRef<HTMLButtonElement>(null);
	const deleteRef = useRef<HTMLButtonElement>(null);
	const takeDownRef = useRef<HTMLButtonElement>(null);
	const focusReturn = useRef<FocusReturn | null>(null);
	// What the row shows now, for an answer that arrives later: an edit
	// taken after the person already left it must not move focus again.
	const modeNow = useRef(mode);
	modeNow.current = mode;
	const author = directory.get(message.author);
	// Given where the conversation is one agent's, and its files can be read.
	const fileLinks = useChatFileLinks();
	// The message this one answers in words, which its quote names.
	const answered =
		message.deletedAtMs === undefined && message.answers?.value === undefined ? message.answers?.seq : undefined;
	const { organization, listed } = useChannelsSelection();
	const unnamed = unnamedAuthor(message, viewer, organization);
	const here = listed.find((each) => each.key === conversation);
	const place = here?.conversation;
	const closed = here?.placeNotice === "closed";
	// An edit or deletion of one's own message the host has not answered.
	const unsentChange =
		message.author === viewer
			? snapshot.unsent
					?.get(conversation)
					?.find((kept) => kept.change !== "post" && kept.message === message.clientId)
			: undefined;
	const refusedChanges = (message.author === viewer ? (snapshot.refused?.get(conversation) ?? []) : []).filter(
		(refused) => refused.change !== "post" && refused.message === message.clientId,
	);
	const controls = messageControls(granted, message, viewer, inThread, {
		channel: place?.kind === "channel",
		organizationGranted: organization?.granted ?? [],
		closed,
		keptEdit: unsentChange?.change === "edit",
		answers: place?.kind === "dm" && organization?.answers === true,
	});
	// The confirm names the author and the place as the system's prompt
	// does, so an owner is asked about one message only once in words.
	const takeDownQuestion =
		controls.takeDown && author && organization && place?.name
			? author.kind === "person"
				? t("team.message.takeDownPerson", {
						person: author.name,
						handle: author.handle,
						channel: place.name,
						workspace: workspaceLabel(organization),
					})
				: t("team.message.takeDownAgent", {
						channel: place.name,
						workspace: workspaceLabel(organization),
					})
			: undefined;
	const mentioned = useMemo(
		() => message.mentions.flatMap((id) => directory.get(id) ?? []),
		[message.mentions, directory],
	);
	const deleted = message.deletedAtMs !== undefined;
	const line = author && teamPrincipalLine(snapshot, author, organization);

	useEffect(() => {
		const to = focusReturn.current;
		if (mode !== "read" || !to) return;
		focusReturn.current = null;
		const target = { edit: editRef, delete: deleteRef, takeDown: takeDownRef, row: rowRef }[to]
			.current;
		(target ?? rowRef.current)?.focus();
	}, [mode, deleted]);

	const finish = (to: FocusReturn) => {
		if (modeNow.current === "read") return;
		focusReturn.current = to;
		setMode("read");
	};
	// What it asked to confirm is offered no more: the row is as it was.
	const withdrawn = mode === "confirmDelete" && !controls.remove;
	useEffect(() => {
		if (!withdrawn) return;
		// Its confirm had the focus, and took it along: the row has it now. A
		// person who went on elsewhere is left there.
		const { activeElement } = document;
		if (!activeElement || activeElement === document.body) focusReturn.current = "row";
		setMode("read");
	}, [withdrawn]);
	/** Sends one request and says what the host answered; true when taken, or
	 * kept to be sent again. */
	const request = async (send: () => Promise<TeamOutcome>) => {
		setBusy(true);
		const outcome = await settle(send);
		setBusy(false);
		// Kept to be sent again, it is said once, under the message, with why.
		const kept = !outcome.taken && outcome.notice.reason === "not_sent";
		setNotice(kept ? undefined : outcome.notice);
		return outcome.taken || kept;
	};
	const { seq } = message;

	const focusRow = () => rowRef.current?.focus();
	const unsettled = (
		<>
			{unsentChange && <TeamUnsentChangeLine conversation={conversation} kept={unsentChange} onGone={focusRow} />}
			<TeamRefusedChanges conversation={conversation} refused={refusedChanges} onGone={focusRow} />
		</>
	);

	const removed = message.shownAs === "removed";
	const startEdit = () => {
		setNotice(undefined);
		setMode("edit");
	};
	// The box quotes it and takes the focus.
	const answer = () =>
		useComposerDrafts.getState().change(draftPlace(conversation), () => ({ answers: { seq } }));
	const startTakeDown = () => {
		setNotice(undefined);
		setMode("confirmTakeDown");
	};
	const sentSecret = message.author === viewer && (actions.secrets?.sent || actions.serverOnce?.offers?.sent) && isSentSecret(message);
	// Its agent never got it, or may not have.
	const missed = message.notDelivered?.some(({ reason }) => canSendAgain(reason)) === true;
	// Where its words stand below again for an agent, what became of them is
	// said there.
	const messages = snapshot.messages.get(conversation);
	const beside = missed ? (messages ?? []) : [];
	const notDelivered = message.notDelivered?.filter(
		({ agent, reason }) =>
			!canSendAgain(reason) || !beside.some((each) => each.author === viewer && each.clientId === sentAgainAs(message, agent)),
	);
	// One's own words, as an edit takes them: a question or a chosen answer
	// stands once.
	const sendAgain = controls.edit && !sentSecret ? actions.sendAgain : undefined;
	// A thread reaches the agent that started it with every message. Another
	// agent's message can't go there again without that one getting it twice.
	const starter = beside.find((each) => each.seq === message.threadRoot)?.author;
	const reachesOnly = (agent: PrincipalId) =>
		message.threadRoot === undefined || starter === agent || (starter !== undefined && snapshot.directory.get(starter)?.kind === "person");
	const receipt = visibleReceipt(message);
	const retracted = message.author === viewer ? message.agentDelivery?.retractionTaken : undefined;
	// Text, files, question, choices.
	const body = deleted || mode === "edit" ? message.body : messageDisplayBody(message, t);
	const { words, question } =
		message.ask?.response && message.attachments?.length
			? questionApart(body)
			: { words: body, question: "" };
	const said = (body: string) => (
		<TeamMessageContent
			body={body}
			literalQuote={message.author === viewer && isQuestionPostId(message.clientId)}
			mentions={mentioned}
			viewer={viewer}
			// An agent names files in its own folder; a person's words may
			// mean any.
			files={author?.kind === "agent" ? fileLinks : undefined}
			// A reading line length, whatever the column's width.
			className="max-w-[var(--prose-message-max-width,75ch)]"
		/>
	);
	const content = words || !question ? said(words) : null;
	// While it is edited or asks to confirm, a right-click is the field's.
	const offered =
		mode === "read" && !removed ? { ...controls, takeDown: takeDownQuestion !== undefined } : NO_MESSAGE_CONTROLS;
	const row = removed ? (
		removedRow(rowRef, unsettled)
	) : (
		<article
			ref={rowRef}
			tabIndex={-1}
			data-slot="team-message"
			aria-label={author?.name}
			className={cn(
				"group/message relative -mx-2 grid grid-cols-[1.5rem_minmax(0,1fr)] gap-x-2.5 rounded-md px-2 py-0.5 outline-none hover:bg-glass-tint-hover/60 focus-visible:ring-2 focus-visible:ring-ring/50",
				!grouped && "mt-3",
				mode !== "read" && "bg-glass-tint-hover/60",
			)}
			{...rightClickSelection}
		>
			{!grouped && (
				<TeamAvatar principal={author} unnamed={unnamed} size={24} live={false} className="row-span-2 mt-0.5" />
			)}
			{!grouped && (
				<header className="col-start-2 flex h-6 min-w-0 items-baseline gap-1.5 pt-0.5">
					<span className="truncate text-xs font-medium text-foreground">
						<TeamName name={author?.name} unnamed={unnamed} />
					</span>
					{line && <span className="shrink-0 truncate text-meta text-muted-foreground">{line}</span>}
					{message.onBehalfOf && message.onBehalfOf.length > 0 && (
						<span className="shrink-0 truncate text-meta text-muted-foreground">
							{t("team.message.forPeople", { names: principalNames(directory, message.onBehalfOf) })}
						</span>
					)}
					<time
						dateTime={new Date(message.createdAtMs).toISOString()}
						className="shrink-0 text-meta text-muted-foreground tabular-nums"
					>
						{clockTime(message.createdAtMs)}
					</time>
					{message.editedAtMs !== undefined && !deleted && (
						<span className="shrink-0 text-meta text-muted-foreground">
							{t("team.message.edited")}
						</span>
					)}
				</header>
			)}
			<div className="col-start-2 flex min-w-0 flex-col gap-1.5">
				{/* A reply in words. What was chosen on a question's card shows there. */}
				{answered !== undefined && (
					<TeamMessageQuote
						quote={messageQuote(messages, answered)}
						onGo={() => useChannelsView.getState().goToMessage(conversation, answered)}
						// As wide as its own words, and no wider than those it stands above.
						className="w-fit max-w-[min(var(--prose-message-max-width,75ch),100%)]"
					/>
				)}
				{deleted ? (
					<p className={cn("m-0 text-muted-foreground", ITALIC_CLASS)}>{retracted === undefined
						? t("team.message.deleted")
						: t(retracted ? "team.message.retractionTaken" : "team.message.retractionPending")}</p>
				) : mode === "edit" ? (
					<EditBody
						toAgent={editGoesToAgent(message)}
						body={message.body}
						busy={busy}
						closed={closed}
						onCancel={() => {
							setNotice(undefined);
							finish("edit");
						}}
						onFiles={() => setNotice({ reason: "files" })}
						onSave={(body) =>
							void request(() => actions.edit(conversation, seq, body)).then(
								(taken) => taken && finish("edit"),
							)
						}
					/>
				) : (
					sentSecret ? (
						<SecretCard key={message.clientId} conversation={conversation} message={message} closed={closed}>{content}</SecretCard>
					) : content
				)}
				{!deleted && <TeamAttachments conversation={conversation} message={message} />}
				{!deleted && mode !== "edit" && question && said(question)}
				{!deleted && (message.ask?.response || message.ask?.permission) && (
					<TeamAsk conversation={conversation} message={message} />
				)}
				{message.choices && controls.answer && organization?.personal && place &&
					suggestedReplySeq(snapshot, conversation, place, inThread) === seq && (
						<SuggestedReplies key={message.id} conversation={conversation} seq={seq} choices={message.choices} />
					)}
				{!deleted && versions && <TeamVersions conversation={conversation} versions={versions} asked={asked} />}
				{!deleted && newer !== undefined && <TeamNewerVersion conversation={conversation} seq={newer} />}
				{!deleted && (
					<Reactions
						message={message}
						viewer={viewer}
						canReact={controls.react && !busy}
						onToggle={(emoji, on) =>
							void request(() => actions.react(conversation, seq, emoji, on))
						}
					/>
				)}
				{thread && <ThreadLine thread={thread} onOpen={(opener) => onOpenThread(seq, opener)} />}
				<NotDeliveredLines
					message={{ ...message, notDelivered }}
					busy={busy}
					sendsAgain={sendAgain && reachesOnly}
					onSendAgain={sendAgain && ((agent) => void request(() => sendAgain(conversation, seq, agent)))}
				/>
				{!deleted && !sentSecret && message.author === viewer && organization?.personal && place?.kind === "dm" && receipt && (
					<p className="mt-1 text-[11px] text-muted-foreground" role="status">
						{t(`team.message.receipt.${receipt}`)}
					</p>
				)}
				{mode === "confirmDelete" && controls.remove && (
					<InlineConfirmRow
						question={deleteAfterRead(message)
							? t("team.message.deleteAfterRead")
							: t("team.message.deleteQuestion")}
						confirmLabel={t("team.message.delete")}
						cancelLabel={t("common.cancel")}
						busy={busy}
						onCancel={() => finish("delete")}
						onConfirm={() =>
							void request(() => actions.remove(conversation, seq)).then((taken) =>
								finish(taken ? "row" : "delete"),
							)
						}
					/>
				)}
				{unsettled}
				{mode === "confirmTakeDown" && takeDownQuestion && (
					<InlineConfirmRow
						question={takeDownQuestion}
						confirmLabel={t("team.message.takeDownConfirm")}
						cancelLabel={t("common.cancel")}
						busy={busy}
						onCancel={() => finish("takeDown")}
						onConfirm={() =>
							void request(() => actions.takeDown(conversation, seq).then(alreadyTakenDown)).then(
								(taken) => finish(taken ? "row" : "takeDown"),
							)
						}
					/>
				)}
				{notice && <TeamInlineNotice notice={notice} />}
			</div>
			{mode === "read" && (
				<MessageActions
					controls={offered}
					body={body}
					editRef={editRef}
					deleteRef={deleteRef}
					takeDownRef={takeDownRef}
					onReact={(emoji) => {
						const given = message.reactions?.some(
							(reaction) => reaction.emoji === emoji && reaction.by.includes(viewer),
						);
						void request(() => actions.react(conversation, seq, emoji, !given));
					}}
					onAnswer={answer}
					onReply={(opener) => onOpenThread(seq, opener)}
					onEdit={startEdit}
					onRemove={() => setMode("confirmDelete")}
					onTakeDown={startTakeDown}
				/>
			)}
		</article>
	);
	return (
		<MessageMenu
			controls={offered}
			body={body}
			onAnswer={answer}
			onReply={() => rowRef.current && onOpenThread(seq, rowRef.current)}
			onEdit={startEdit}
			onRemove={() => setMode("confirmDelete")}
			onTakeDown={startTakeDown}
		>
			{row}
		</MessageMenu>
	);
}
