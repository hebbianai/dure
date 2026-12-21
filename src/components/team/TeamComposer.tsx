import { AtSign, FileText, Paperclip, Reply, X } from "lucide-react";
import { useAreaFileDrops } from "@/components/files/FileDropArea";
import { useWorkFileMentions } from "@/components/work/useWorkFileMentions";
import { TeamComposerClosed, TeamPlaceLine } from "@/components/team/TeamHostNotice";
import { TeamUnsettledPosts } from "@/components/team/TeamUnsent";
import { useChannelsSelection, usePlaceNotice } from "@/components/team/useChannelsSelection";
import { Button } from "@/components/ui/button";
import { type ReactNode, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import { ChatComposerAttachments } from "@/components/agents/chat/ChatAttachments";
import { ChatComposerPalette } from "@/components/agents/chat/ChatComposerPalette";
import {
	CHAT_COMPOSER_INSET,
	ChatComposerSendButton,
	ChatComposerShell,
} from "@/components/agents/chat/ChatComposerShell";
import { useComposerPalette } from "@/components/agents/chat/useComposerPalette";
import { usePromptAttachments } from "@/components/agents/usePromptAttachments";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { TeamAvatar } from "@/components/team/TeamAvatar";
import { TeamMessageQuote } from "@/components/team/TeamMessageQuote";
import { TeamNoticeText } from "@/components/team/TeamNotice";
import { IconButton } from "@/components/ui/icon-button";
import { t } from "@/lib/i18n";
import type { NativeSearchFileContext } from "@/lib/search/nativeSearchCatalog";
import { useChannelsView } from "@/lib/team/channelsViewStore";
import { type ComposerDraft, draftAt, draftPlace, useComposerDrafts } from "@/lib/team/composerDrafts";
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
import { draftWarnings, settle } from "@/lib/team/teamNotices";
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
export function TeamComposer({
	conversation,
	granted,
	threadRoot,
	placeholder,
	to,
	focusRequested,
	onFocusRequestHandled,
	fileContext,
}: {
	conversation: ConversationKey;
	granted: readonly string[];
	threadRoot?: number;
	placeholder: string;
	to?: ReactNode;
	/** An explicit action asked for this box; ordinary navigation never does. */
	focusRequested?: boolean;
	onFocusRequestHandled?: () => void;
	/** Explicit checkout context for `@` project-file search in a Work direct
	 * conversation (#3326). Absent in group channels, where `@` lists people. */
	fileContext?: NativeSearchFileContext;
}) {
	const { snapshot, actions } = useTeamChannels();
	const controls = composerControls(granted, threadRoot !== undefined);
	// What is written stays when this field goes, as with another
	// conversation on screen; and so does that it is on its way.
	const here = draftPlace(conversation, threadRoot);
	const { body: draft, chosen, files, answers, notice, sending } = useComposerDrafts((state) => draftAt(state, here));
	const { change, leave } = useComposerDrafts.getState();
	const changeDraft = (changed: Partial<ComposerDraft>) => change(here, () => changed);
	const setDraft = (body: string) => changeDraft({ body });
	const setNotice = (said: TeamNotice | undefined) => changeDraft({ notice: said });
	useEffect(() => () => leave(here), [leave, here]);
	const [caret, setCaret] = useState(0);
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
		setCaret(end);
	};
	const { organization, listed } = useChannelsSelection();
	const place = usePlaceNotice(conversation);
	// One message can be replied to: a direct conversation whose host keeps
	// which one.
	const replies =
		threadRoot === undefined &&
		organization?.answers === true &&
		listed.find((each) => each.key === conversation)?.conversation.kind === "dm";
	const inputRef = useRef<HTMLTextAreaElement>(null);
	const fileRef = useRef<HTMLInputElement>(null);
	const pendingCaret = useRef<number | null>(null);
	useLayoutEffect(() => {
		if (!focusRequested || !inputRef.current) return;
		inputRef.current.focus();
		onFocusRequestHandled?.();
	}, [focusRequested, onFocusRequestHandled, place, controls]);

	useLayoutEffect(() => {
		const at = pendingCaret.current;
		if (at === null || !inputRef.current) return;
		pendingCaret.current = null;
		inputRef.current.setSelectionRange(at, at);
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
			(snapshot.members.get(conversation) ?? []).flatMap((id) => {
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
		pendingCaret.current = next.caret;
		change(here, ({ chosen }) => (chosen.includes(principal) ? {} : { chosen: [...chosen, principal] }));
	};
	const chooseFile = (file: WorkFileMentionCandidate) => {
		if (!fileMentions.query) return;
		const next = insertFileMention(draft, fileMentions.query, file.relativePath);
		setDraft(next.text);
		pendingCaret.current = next.caret;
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
	const warnings = draftWarnings(snapshot, mentions);
	// The message replied to, while it is still there to be quoted.
	const quoted = answers && messageQuote(snapshot.messages.get(conversation), answers.seq);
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
		if (!draft.trim() && files.length === 0) return;
		changeDraft({ sending: true });
		const outcome = await settle(() =>
			actions.post(conversation, { body: draft, mentions, files, answers: replyTo?.seq }, threadRoot),
		);
		// One this device keeps is above, with why: nothing more is said here.
		const kept = !outcome.taken && outcome.notice.reason === NOT_SENT;
		// A refused post keeps its draft; one that went out, limited or not,
		// clears it. So does one that is kept: Enter here would send the same
		// words as another message. A file dropped while it went stays.
		const clears = outcome.taken || kept;
		change(here, (now) => ({
			sending: false,
			notice: kept ? undefined : outcome.notice,
			...(clears
				? { body: "", chosen: [], files: now.files.filter((file) => !files.includes(file)), answers: undefined }
				: {}),
		}));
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
	const unsettled = (editable: boolean) => (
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
			<div className={CHAT_COMPOSER_INSET}>
				{unsettled(false)}
				<p className="m-0 pb-3 text-center text-meta text-muted-foreground">
					{t("team.composer.readOnly")}
				</p>
			</div>
		);
	}

	// The same component as the composer, so a draft stays behind it.
	if (place === "closed") {
		return (
			<div className={CHAT_COMPOSER_INSET}>
				{unsettled(false)}
				<TeamComposerClosed
					onWriteAnyway={() => {
						opened.current = true;
						actions.writeAnyway(conversation);
					}}
				/>
			</div>
		);
	}

	return (
		<ChatComposerShell
			to={to}
			layout="start"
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
					{notice && (
						<ChatAlert
							tone="warn"
							role="status"
							className="mb-2"
							dismiss={{ label: t("common.close"), onClick: () => setNotice(undefined) }}
							// Too many not sent yet: says how many, and sends them all again.
							action={
								notice.reason === "too_many_unsent" && organization ? (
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
					{warnings.length > 0 && (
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
					: mentionPalette.open && (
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
					{replyTo && (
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
					<ChatComposerAttachments attachments={files} onRemove={attachments.remove} />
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
					setCaret(inputRef.current?.selectionStart ?? value.length);
					activePalette.restart();
				},
				onFocus: (event) => enter(event.currentTarget),
				onSelect: (event) => setCaret(event.currentTarget.selectionStart),
				onCompositionStart: () => setComposing(true),
				onCompositionEnd: (event) => {
					setComposing(false);
					setCaret(event.currentTarget.selectionStart);
				},
				onKeyDown: (event) => {
					activePalette.onKeyDown(event);
					if (event.defaultPrevented || event.nativeEvent.isComposing || !replies) return;
					// As chat apps do: Up in an empty box picks the newest message,
					// and Esc lets the quote go.
					if (event.key === "ArrowUp" && !draft && !answers) {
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
					{(controls.mentionPeople || controls.mentionAgents) && (
						<IconButton
							title={t("team.composer.mention")}
							onClick={() => {
								const input = inputRef.current;
								input?.focus();
								const at = input?.selectionStart ?? draft.length;
								const before = draft.slice(0, at);
								const insert = before && !/\s$/.test(before) ? " @" : "@";
								setDraft(before + insert + draft.slice(at));
								pendingCaret.current = at + insert.length;
							}}
						>
							<AtSign aria-hidden="true" />
						</IconButton>
					)}
				</>
			}
			action={
				<ChatComposerSendButton disabled={sending || (!draft.trim() && files.length === 0)} />
			}
		/>
	);
}
