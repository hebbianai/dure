import { AtSign, FileText, Paperclip, Reply, X } from "lucide-react";
import { useAreaFileDrops } from "@/components/files/FileDropArea";
import { useDraftAttachmentPictures } from "@/components/files/useDraftAttachmentPictures";
import { useWorkFileMentions } from "@/components/work/useWorkFileMentions";
import { TeamComposerClosed, TeamPlaceLine } from "@/components/team/TeamHostNotice";
import { TeamUnsettledPosts } from "@/components/team/TeamUnsent";
import { useComposerConversation } from "@/components/team/useChannelsSelection";
import { Button } from "@/components/ui/button";
import { type ReactNode, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import { ChatComposerAttachments } from "@/components/agents/chat/ChatAttachments";
import { ChatComposerPalette } from "@/components/agents/chat/ChatComposerPalette";
import { ChatPrivateRefusal } from "@/components/agents/chat/ChatPrivateRefusal";
import type { ChatColumnLayout } from "@/components/agents/chat/AgentChatVirtualTimeline";
import {
	ChatComposerPlace,
	ChatComposerSendButton,
	ChatComposerShell,
} from "@/components/agents/chat/ChatComposerShell";
import { useComposerPalette } from "@/components/agents/chat/useComposerPalette";
import { usePromptAttachments } from "@/components/agents/usePromptAttachments";
import { TeamAvatar } from "@/components/team/TeamAvatar";
import { TeamMessageQuote } from "@/components/team/TeamMessageQuote";
import { TeamNoticeText } from "@/components/team/TeamNotice";
import { IconButton } from "@/components/ui/icon-button";
import { t } from "@/lib/i18n";
import type { NativeSearchFileContext } from "@/lib/search/nativeSearchCatalog";
import { useChannelsView } from "@/lib/team/channelsViewStore";
import { type ComposerDraft, type DraftPlace, draftAt, draftPlace, useComposerDrafts } from "@/lib/team/composerDrafts";
import { sendComposerDraft } from "@/lib/team/composerSend";
import { composerControls } from "@/lib/team/grantedControls";
import {
	draftMentions,
	insertMention,
	matchMentionCandidates,
	mentionQueryAt,
} from "@/lib/team/mentionQuery";
import { messageQuote, newestToAnswer } from "@/lib/team/messageQuote";
import { nameInWords, teamPrincipalLine } from "@/lib/team/principalLine";
import {
	type ConversationKey,
	principalName,
	type TeamDraftFile,
	type TeamNotice,
	type TeamPrincipal,
	type TeamRefusedChange,
} from "@/lib/team/teamModel";
import { PRIVATE_DETAILS, draftWarnings, noticeText, settle } from "@/lib/team/teamNotices";
import { type WorkFileMentionCandidate, insertFileMention } from "@/lib/work/workFileMention";

/** A post this device keeps until the host answers it. */
const NOT_SENT = "not_sent";

/** The composer of a conversation or a thread, on the floating glass box
 * every Dure chat shares. `@` lists the conversation's people and agents
 * and records the one picked, by id (design 9.2). Files picked, pasted or
 * dropped ride as chips, taken as a Chat agent's box takes them
 * (usePromptAttachments); so are those dropped on the conversation around
 * it (FileDropArea).
 * Before sending it says which mentioned agent will not get the message;
 * after, why the host refused or limited it. It offers only what the host
 * grants here. A message picked to be replied to is quoted above the words,
 * until it is sent or dropped. */
export function TeamComposer({ conversation, threadRoot, granted, ...props }: ComposerProps & {
	conversation: ConversationKey;
	granted: readonly string[];
	threadRoot?: number;
}) {
	const channel = useComposerConversation(conversation, threadRoot);
	const here = draftPlace(conversation, threadRoot);
	return <MessageComposer {...props} here={here} channel={channel}
		controls={composerControls(granted, threadRoot !== undefined)}
		send={() => sendComposerDraft(here, {
			conversation, threadRoot, messages: () => channel.snapshot.messages.get(conversation),
			post: channel.actions.post,
		})} />;
}

interface ComposerProps {
	placeholder: string;
	to?: ReactNode;
	extraControl?: ReactNode;
	/** An explicit action asked for this box; ordinary navigation never does. */
	focusRequested?: boolean;
	onFocusRequestHandled?: () => void;
	/** Explicit checkout context for `@` project-file search in a Work direct
	 * conversation (#3326). Absent in group channels, where `@` lists people. */
	fileContext?: NativeSearchFileContext;
}

/** The same box holds the first draft before it has a conversation to post to. */
export function MessageComposer({
	here, channel, controls, send, placeholder, to, extraControl, focusRequested, onFocusRequestHandled, fileContext, layout = "start", focusOnSubmit, directOnly,
}: ComposerProps & {
	here: DraftPlace;
	layout?: ChatColumnLayout;
	channel?: ReturnType<typeof useComposerConversation>;
	controls: ReturnType<typeof composerControls>;
	send: () => Promise<unknown>;
	focusOnSubmit?: boolean;
	directOnly?: boolean;
}) {
	const { snapshot, actions, conversation, threadRoot, organization, place, replies } = channel ?? {};
	const { body: draft, chosen, files, answers, notice, sending } = useComposerDrafts((state) => draftAt(state, here));
	const { change: update, leave } = useComposerDrafts.getState();
	const change: typeof update = directOnly
		? (place, edit) => update(place, (draft) => ({ ...edit(draft), directOnly: true }))
		: update;
	const changeDraft = (changed: Partial<ComposerDraft>) => change(here, () => changed);
	const setDraft = (body: string) => changeDraft({ body });
	const setNotice = (said: TeamNotice | undefined) => changeDraft({ notice: said });
	useEffect(() => () => leave(here), [leave, here]);
	const [caret, setCaret] = useState(0);
	const speechBefore = useRef(0);
	const [composing, setComposing] = useState(false);
	// A field that came back starts at its first letter: the person goes on
	// where the words end. A click says where itself, after this. Each field
	// once: another one stands here after the composer was closed.
	const entered = useRef<HTMLTextAreaElement>(null);
	const enter = (input: HTMLTextAreaElement) => {
		if (entered.current === input) return;
		entered.current = input;
		const end = input.value.length;
		input.setSelectionRange(end, end);
		setCaret(end - speechBefore.current);
	};
	const inputRef = useRef<HTMLTextAreaElement>(null);
	const fileRef = useRef<HTMLInputElement>(null);
	const pendingCaret = useRef<{ at: number; visible: number } | null>(null);
	const placeCaret = (at: number) => {
		pendingCaret.current = { at, visible: at + speechBefore.current };
	};
	useLayoutEffect(() => {
		if (!focusRequested || !inputRef.current) return;
		inputRef.current.focus();
		onFocusRequestHandled?.();
	}, [focusRequested, onFocusRequestHandled, place, controls]);

	useLayoutEffect(() => {
		if (!pendingCaret.current || !inputRef.current) return;
		const { at, visible } = pendingCaret.current;
		pendingCaret.current = null;
		inputRef.current.setSelectionRange(visible, visible);
		setCaret(at);
	});

	// The button the person pressed is gone: they go on in the field.
	const opened = useRef(false);
	useLayoutEffect(() => {
		if (place === "closed" || !opened.current) return;
		opened.current = false;
		inputRef.current?.focus();
	}, [place]);

	const candidates = useMemo(
		() =>
			!snapshot || !conversation ? [] : (snapshot.members.get(conversation) ?? []).flatMap((id) => {
				const principal = snapshot.directory.get(id);
				if (!principal || id === snapshot.viewer) return [];
				const allowed =
					principal.kind === "agent" ? controls.mentionAgents : controls.mentionPeople;
				return allowed ? [principal] : [];
			}),
		[snapshot, conversation, controls.mentionAgents, controls.mentionPeople],
	);
	const query = mentionQueryAt(draft, caret);
	const matches = query ? matchMentionCandidates(candidates, query.query) : [];
	const filePickerEnabled =
		fileContext !== undefined &&
		!controls.mentionPeople &&
		!controls.mentionAgents;
	const fileMentions = useWorkFileMentions({
		context: fileContext,
		text: draft,
		caret,
		composing,
		enabled: filePickerEnabled,
	});
	const choose = (principal: TeamPrincipal) => {
		if (!query) return;
		const next = insertMention(draft, query, principal.handle);
		setDraft(next.text);
		placeCaret(next.caret);
		change(here, ({ chosen }) => (chosen.includes(principal) ? {} : { chosen: [...chosen, principal] }));
	};
	const chooseFile = (file: WorkFileMentionCandidate) => {
		if (!fileMentions.query) return;
		const next = insertFileMention(draft, fileMentions.query, file.relativePath);
		setDraft(next.text);
		placeCaret(next.caret);
	};
	const mentionPalette = useComposerPalette({
		items: matches,
		draft,
		onChoose: (principal) => choose(principal),
	});
	const filePalette = useComposerPalette({
		items: fileMentions.items,
		draft,
		onChoose: (file) => chooseFile(file),
	});
	const activePalette = filePickerEnabled ? filePalette : mentionPalette;
	const mentions = draftMentions(draft, chosen);
	const warnings = snapshot ? draftWarnings(snapshot, mentions) : [];
	// The message replied to, while it is still there to be quoted.
	const quoted = answers && snapshot && conversation && messageQuote(snapshot.messages.get(conversation), answers.seq);
	const replyTo = quoted?.is === "words" ? quoted : undefined;
	// One picked while this conversation's field is on screen: the person
	// goes on in it. Another conversation coming on screen takes no focus.
	const answered = useRef({ here, answers });
	useEffect(() => {
		const before = answered.current;
		answered.current = { here, answers };
		if (answers && before.here === here && before.answers !== answers) inputRef.current?.focus();
	}, [here, answers]);

	const submit = async () => {
		if (sending) return;
		// A file still being read goes with it: this comes back once it is in.
		if (attachments.deferSubmit()) return;
		if (focusOnSubmit) inputRef.current?.focus({ preventScroll: true });
		await send();
	};
	// Why a file was not taken, where it was brought.
	const [attachError, setAttachError] = useState<{ at: string; text: string }>();
	const attachments = usePromptAttachments<TeamDraftFile>({
		attachments: [...files],
		setAttachments: (next) =>
			change(here, ({ files }) => ({ files: typeof next === "function" ? next([...files]) : next })),
		scope: here,
		unavailable: controls.upload ? undefined : t("team.notice.noFiles"),
		onError: (text) => setAttachError({ at: here, text }),
		onAttach: () => setAttachError(undefined),
		onReadyToSubmit: () => void submit(),
		keep: (payload, file) => ({ ...payload, mediaType: file.type, bytes: file.size }),
	});
	const pictureOf = useDraftAttachmentPictures(files);
	// The person goes on in the field, as after a drop on it.
	useAreaFileDrops(
		controls.write && place !== "closed"
			? (dropped) => {
					inputRef.current?.focus();
					attachments.take(dropped);
				}
			: undefined,
	);
	const takeBack = (refused: TeamRefusedChange) => {
		if (!snapshot || !actions || !conversation) return;
		const words = refused.body ?? "";
		const mentioned = (refused.mentions ?? []).flatMap((id) => snapshot.directory.get(id) ?? []);
		// Its files were sent already: they go again as they are.
		const carried = (refused.attachments ?? []).map((sent) => ({
			fileName: sent.name,
			mediaType: sent.mediaType,
			bytes: sent.bytes,
			sent,
		}));
		change(here, ({ body, chosen, files }) => ({
			// After what the person wrote since, never over it.
			body: body.trim() ? `${body}\n\n${words}` : words,
			chosen: [...chosen, ...mentioned.filter((principal) => !chosen.includes(principal))],
			files: [...files, ...carried],
			// What it replied to, unless another one was picked since.
			...(refused.answers && refused.answers.value === undefined ? { answers: answers ?? { seq: refused.answers.seq } } : {}),
			notice: undefined,
		}));
		actions.closeRefused(conversation, refused.id);
		inputRef.current?.focus();
	};
	const unsettled = (editable: boolean) => conversation && (
		<TeamUnsettledPosts
			conversation={conversation}
			threadRoot={threadRoot}
			// What is under way clears the field as it goes out.
			busy={sending}
			onEdit={editable ? takeBack : undefined}
			onGone={() => inputRef.current?.focus()}
		/>
	);
	if (!controls.write) {
		return (
			<ChatComposerPlace>
				{unsettled(false)}
				<p className="m-0 pb-3 text-center text-meta text-muted-foreground">
					{t("team.composer.readOnly")}
				</p>
			</ChatComposerPlace>
		);
	}

	// The same component as the composer, so a draft stays behind it.
	if (place === "closed" && actions && conversation) {
		return (
			<ChatComposerPlace>
				{unsettled(false)}
				<TeamComposerClosed
					onWriteAnyway={() => {
						opened.current = true;
						actions.writeAnyway(conversation);
					}}
				/>
			</ChatComposerPlace>
		);
	}

	return (
		<ChatComposerShell
			key={here}
			holdSubmit={attachments.holdSubmit}
			to={to}
			layout={layout}
			onSubmit={() => void submit()}
			notices={
				<>
					{place === "told" && <TeamPlaceLine />}
					{unsettled(true)}
					{attachError?.at === here && (
						<ChatAlert
							tone="warn"
							role="status"
							className="mb-2"
							dismiss={{ label: t("common.close"), onClick: () => setAttachError(undefined) }}
						>
							{attachError.text}
						</ChatAlert>
					)}
					{notice?.reason === PRIVATE_DETAILS ? (
						<ChatPrivateRefusal
							message={noticeText(notice)}
							disabled={sending || !controls.write}
							onSendAnyway={() => {
								// The button goes with what it sends.
								inputRef.current?.focus({ preventScroll: true });
								void submit();
							}}
						/>
					) : notice && (
						<ChatAlert
							tone="warn"
							role="status"
							className="mb-2"
							dismiss={{ label: t("common.close"), onClick: () => setNotice(undefined) }}
							// Too many not sent yet: says how many, and sends them all again.
							action={
								notice.reason === "too_many_unsent" && organization && actions ? (
									<Button
										type="button"
										size="xs"
										variant="attention"
										onClick={async () => {
											const outcome = await settle(() => actions.tryAllAgain(organization.id));
											const said = outcome.taken ? undefined : outcome.notice;
											// Fewer are left than before: there is room for this one.
											const room = (said?.count ?? 0) < (notice.count ?? 0);
											const next = said?.reason !== NOT_SENT ? said : room ? undefined : notice;
											// Closed or left behind meanwhile, it stays gone; and what
											// was said since stands.
											change(here, (now) => (now.notice === notice ? { notice: next } : {}));
										}}
									>
										{t("team.unsent.tryAllAgain")}
									</Button>
								) : undefined
							}
						>
							<TeamNoticeText notice={notice} />
						</ChatAlert>
					)}
					{snapshot && warnings.length > 0 && (
						<ul
							role="status"
							className="m-0 mb-1.5 flex list-none flex-col gap-0.5 px-2 text-meta text-muted-foreground"
						>
							{warnings.map((warning) => (
								<li key={warning.agent} data-slot="team-draft-warning">
									{t(warning.key, { agent: nameInWords(principalName(snapshot.directory, warning.agent)) })}
								</li>
							))}
						</ul>
					)}
				</>
			}
			popover={
				filePickerEnabled
					? filePalette.open && (
							<ChatComposerPalette
								{...filePalette.list}
								label={t("team.composer.filesLabel")}
								itemKey={(file) => file.id}
								onChoose={chooseFile}
								renderItem={(file) => (
									<span className="flex min-w-0 flex-1 items-center gap-2">
										<FileText aria-hidden="true" className="size-3.5 shrink-0 text-muted-foreground" />
										<span className="shrink-0 text-foreground">{file.basename}</span>
										<span className="min-w-0 truncate font-mono text-muted-foreground">
											{file.relativePath}
										</span>
									</span>
								)}
							/>
						)
					: snapshot && mentionPalette.open && (
							<ChatComposerPalette
								{...mentionPalette.list}
								label={t("team.composer.mentionsLabel")}
								itemKey={(principal) => principal.id}
								onChoose={choose}
								renderItem={(principal) => {
									const line = teamPrincipalLine(snapshot, principal, organization);
									return (
										<span className="flex min-w-0 flex-1 items-center gap-2">
											<TeamAvatar principal={principal} size={16} />
											<span className="shrink-0 text-foreground">{principal.name}</span>
											<span className="shrink-0 text-muted-foreground">
												@{principal.handle}
											</span>
											{line && <span className="min-w-0 truncate text-muted-foreground">{line}</span>}
										</span>
									);
								}}
							/>
						)
			}
			header={
				<>
					{conversation && replyTo && (
						<div data-slot="team-reply-to" className="mb-1 flex min-w-0 items-center gap-1.5 pl-1">
							{/* The mark says what the line is for; it stands for the rule. */}
							<Reply
								role="img"
								aria-label={t("team.message.answer")}
								className="size-3.5 shrink-0 text-muted-foreground"
							/>
							<TeamMessageQuote
								quote={replyTo}
								// The person is writing: the focus and the caret stay in the box.
								onGo={() => {
									useChannelsView.getState().goToMessage(conversation, replyTo.seq, { focusStays: true });
									inputRef.current?.focus();
								}}
								className="flex-1 border-l-0 pl-0"
							/>
							<IconButton
								title={t("team.composer.replyDrop")}
								className="size-5 shrink-0"
								onClick={() => {
									changeDraft({ answers: undefined });
									inputRef.current?.focus();
								}}
							>
								<X aria-hidden="true" />
							</IconButton>
						</div>
					)}
					<ChatComposerAttachments
						attachments={files}
						onRemove={attachments.remove}
						pictureOf={pictureOf}
					/>
				</>
			}
			input={{
				ref: inputRef,
				value: draft,
				placeholder,
				"aria-label": placeholder,
				// Read-only, not disabled, while it sends: a disabled field drops
				// focus, and the person keeps typing in the same place after.
				readOnly: sending,
				"aria-busy": sending || undefined,
				onValueChange: (value) => {
					setDraft(value);
					activePalette.restart();
				},
				onFocus: (event) => enter(event.currentTarget),
				onDraftCaret: (at, spoken) => {
					speechBefore.current = spoken;
					setCaret(at);
				},
				onCompositionStart: () => setComposing(true),
				onCompositionEnd: () => setComposing(false),
				onKeyDown: (event) => {
					activePalette.onKeyDown(event);
					if (event.defaultPrevented || event.nativeEvent.isComposing || !replies || !snapshot || !conversation) return;
					// As chat apps do: Up in an empty box picks the newest message,
					// and Esc lets the quote go.
					if (event.key === "ArrowUp" && !event.currentTarget.value && !answers) {
						const newest = newestToAnswer(snapshot.messages.get(conversation));
						if (newest === undefined) return;
						event.preventDefault();
						changeDraft({ answers: { seq: newest } });
					} else if (event.key === "Escape" && replyTo) {
						// The quote goes, and nothing around the box closes with it.
						event.preventDefault();
						event.stopPropagation();
						changeDraft({ answers: undefined });
					}
				},
				...attachments.inputProps,
				...activePalette.inputAria,
			}}
			controls={
				<>
					{controls.upload && (
						<>
							<IconButton
								title={t("team.composer.attach")}
								onClick={() => fileRef.current?.click()}
							>
								<Paperclip aria-hidden="true" />
							</IconButton>
							<input
								ref={fileRef}
								type="file"
								multiple
								hidden
								onChange={(event) => {
									attachments.take([...(event.currentTarget.files ?? [])]);
									event.currentTarget.value = "";
								}}
							/>
						</>
					)}
					{extraControl}
					{(controls.mentionPeople || controls.mentionAgents) && (
						<IconButton
							title={t("team.composer.mention")}
							onClick={() => {
								const input = inputRef.current;
								input?.focus();
								const at = input ? input.selectionStart - speechBefore.current : draft.length;
								const before = draft.slice(0, at);
								const insert = before && !/\s$/.test(before) ? " @" : "@";
								setDraft(before + insert + draft.slice(at));
								placeCaret(at + insert.length);
							}}
						>
							<AtSign aria-hidden="true" />
						</IconButton>
					)}
				</>
			}
			action={
				<ChatComposerSendButton disabled={sending} empty={!draft.trim() && files.length === 0} />
			}
		/>
	);
}
