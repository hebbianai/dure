import { AtSign, Paperclip } from "lucide-react";
import { broughtFiles } from "@/components/team/broughtFiles";
import { TeamComposerClosed, TeamPlaceLine } from "@/components/team/TeamHostNotice";
import { TeamRefusedChanges, TeamUnsentPosts } from "@/components/team/TeamUnsent";
import { useChannelsSelection, usePlaceNotice } from "@/components/team/useChannelsSelection";
import { Button } from "@/components/ui/button";
import { useLayoutEffect, useMemo, useRef, useState } from "react";
import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import { ChatComposerAttachments } from "@/components/agents/chat/ChatAttachments";
import { ChatComposerPalette } from "@/components/agents/chat/ChatComposerPalette";
import {
	CHAT_COMPOSER_INSET,
	ChatComposerSendButton,
	ChatComposerShell,
} from "@/components/agents/chat/ChatComposerShell";
import { useComposerPalette } from "@/components/agents/chat/useComposerPalette";
import { useTeamChannels } from "@/components/team/TeamChannelsContext";
import { TeamAvatar } from "@/components/team/TeamAvatar";
import { TeamNoticeText } from "@/components/team/TeamNotice";
import { IconButton } from "@/components/ui/icon-button";
import { t } from "@/lib/i18n";
import { composerControls } from "@/lib/team/grantedControls";
import {
	draftMentions,
	insertMention,
	matchMentionCandidates,
	mentionQueryAt,
} from "@/lib/team/mentionQuery";
import { nameInWords, teamPrincipalLine } from "@/lib/team/principalLine";
import {
	type ConversationKey,
	principalName,
	type TeamNotice,
	type TeamDraftFile,
	type TeamPrincipal,
	type TeamRefusedChange,
} from "@/lib/team/teamModel";
import { draftWarnings, settle } from "@/lib/team/teamNotices";

/** A post this device keeps until the host answers it. */
const NOT_SENT = "not_sent";

/** The composer of a conversation or a thread, on the floating glass box
 * every Dure chat shares. `@` lists the conversation's people and agents
 * and records the one picked, by id (design 9.2). Files ride as chips.
 * Before sending it says which mentioned agent will not get the message;
 * after, why the host refused or limited it. It offers only what the host
 * grants here. */
export function TeamComposer({
	conversation,
	granted,
	threadRoot,
	placeholder,
}: {
	conversation: ConversationKey;
	granted: readonly string[];
	threadRoot?: number;
	placeholder: string;
}) {
	const { snapshot, actions } = useTeamChannels();
	const controls = composerControls(granted, threadRoot !== undefined);
	const [draft, setDraft] = useState("");
	const [caret, setCaret] = useState(0);
	const [chosen, setChosen] = useState<TeamPrincipal[]>([]);
	const [files, setFiles] = useState<TeamDraftFile[]>([]);
	const [notice, setNotice] = useState<TeamNotice>();
	const { organization } = useChannelsSelection();
	const place = usePlaceNotice(conversation);
	// The person's posts here the host has not answered yet.
	const keptPosts = (snapshot.unsent?.get(conversation) ?? []).filter(
		(kept) => kept.change === "post" && kept.thread === threadRoot,
	);
	// Those it refused since, with their words.
	const refusedPosts = (snapshot.refused?.get(conversation) ?? []).filter(
		(refused) => refused.change === "post" && refused.thread === threadRoot,
	);
	const [sending, setSending] = useState(false);
	const inputRef = useRef<HTMLTextAreaElement>(null);
	const fileRef = useRef<HTMLInputElement>(null);
	const pendingCaret = useRef<number | null>(null);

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
	const choose = (principal: TeamPrincipal) => {
		if (!query) return;
		const next = insertMention(draft, query, principal.handle);
		setDraft(next.text);
		pendingCaret.current = next.caret;
		setChosen((list) => (list.includes(principal) ? list : [...list, principal]));
	};
	const palette = useComposerPalette({
		items: matches,
		draft,
		onChoose: (principal) => choose(principal),
	});
	const mentions = draftMentions(draft, chosen);
	const warnings = draftWarnings(snapshot, mentions);

	const submit = async () => {
		if (sending || (!draft.trim() && files.length === 0)) return;
		setSending(true);
		const outcome = await settle(() =>
			actions.post(conversation, { body: draft, mentions, files }, threadRoot),
		);
		setSending(false);
		// One this device keeps is above, with why: nothing more is said here.
		const kept = !outcome.taken && outcome.notice.reason === NOT_SENT;
		setNotice(kept ? undefined : outcome.notice);
		// A refused post keeps its draft; one that went out, limited or not,
		// clears it. So does one that is kept: Enter here would send the same
		// words as another message.
		if (outcome.taken || kept) {
			setDraft("");
			setChosen([]);
		}
		if (outcome.taken) setFiles([]);
	};
	const pick = (picked: readonly File[]) => {
		if (!controls.upload) {
			setNotice({ reason: "files" });
			return;
		}
		const drafts = picked.map((file) => ({ fileName: file.name, mediaType: file.type, bytes: file.size }));
		setFiles((list) => [...list, ...drafts]);
	};
	const takeBack = (refused: TeamRefusedChange) => {
		const words = refused.body ?? "";
		// After what the person wrote since, never over it.
		setDraft(draft.trim() ? `${draft}\n\n${words}` : words);
		const mentioned = (refused.mentions ?? []).flatMap((id) => snapshot.directory.get(id) ?? []);
		setChosen((list) => [...list, ...mentioned.filter((principal) => !list.includes(principal))]);
		setNotice(undefined);
		actions.closeRefused(conversation, refused.message);
		inputRef.current?.focus();
	};
	const unsettled = (editable: boolean) => (
		<>
			<TeamRefusedChanges
				conversation={conversation}
				refused={refusedPosts}
				className="mb-1.5 px-2"
				onEdit={editable ? takeBack : undefined}
			/>
			<TeamUnsentPosts conversation={conversation} kept={keptPosts} />
		</>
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
			layout="start"
			onSubmit={() => void submit()}
			notices={
				<>
					{place === "told" && <TeamPlaceLine />}
					{unsettled(true)}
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
											setNotice(outcome.taken ? undefined : outcome.notice);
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
				palette.open && (
					<ChatComposerPalette
						{...palette.list}
						label={t("team.composer.mentionsLabel")}
						itemKey={(principal) => principal.id}
						onChoose={choose}
						renderItem={(principal) => {
							const line = teamPrincipalLine(snapshot, principal);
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
				<ChatComposerAttachments
					attachments={files}
					onRemove={(index) => setFiles((list) => list.filter((_, at) => at !== index))}
				/>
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
					palette.restart();
				},
				onSelect: (event) => setCaret(event.currentTarget.selectionStart),
				onKeyDown: palette.onKeyDown,
				...broughtFiles<HTMLTextAreaElement>(pick),
				...palette.inputAria,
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
									pick([...(event.currentTarget.files ?? [])]);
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
								const at = input?.selectionStart ?? draft.length;
								const before = draft.slice(0, at);
								const insert = before && !/\s$/.test(before) ? " @" : "@";
								setDraft(before + insert + draft.slice(at));
								pendingCaret.current = at + insert.length;
								input?.focus();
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
