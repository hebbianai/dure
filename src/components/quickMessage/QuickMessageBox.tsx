import { MonitorUp, Paperclip } from "lucide-react";
import { useCallback, useEffect, useId, useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import { ActionErrorText } from "@/components/agents/chat/ActionErrorText";
import { ChatComposerAttachments } from "@/components/agents/chat/ChatAttachments";
import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import {
	ChatComposerReason,
	ChatComposerSendButton,
	ChatComposerShell,
} from "@/components/agents/chat/ChatComposerShell";
import { usePromptAttachments } from "@/components/agents/usePromptAttachments";
import { useAreaFileDrops } from "@/components/files/FileDropArea";
import {
	QuickMessagePictureNotice,
	QuickMessageQuote,
	QuickMessageTo,
	quickPictureLabel,
} from "@/components/quickMessage/QuickMessageParts";
import { QuickMessagePicker } from "@/components/quickMessage/QuickMessagePicker";
import type { QuickMessageSession } from "@/components/quickMessage/useQuickMessageMirror";
import { useQuickMessagePicture } from "@/components/quickMessage/useQuickMessagePicture";
import { TeamNoticeText } from "@/components/team/TeamNotice";
import { Button } from "@/components/ui/button";
import { IconButton } from "@/components/ui/icon-button";
import { pictureMediaType } from "@/lib/files/draftAttachmentPictures";
import { t } from "@/lib/i18n";
import {
	mirrorFiles,
	mirrorSending,
	mirrorTypedUnanswered,
	mirrorUnanswered,
	mirrorWaits,
} from "@/lib/quickMessage/quickMessageMirror";
import { boxPictures, type QuickPicturePort, smallPicture } from "@/lib/quickMessage/quickMessagePicture";
import type { QuickRecipient } from "@/lib/quickMessage/quickMessageProtocol";
import { composingKey } from "@/lib/ui/imeComposition";

/** A file chip: by its id once the box named it, with its bytes only on the
 * way to the main window. */
interface QuickChip {
	id?: string;
	fileName: string;
	mediaType: string;
	bytes: number;
	dataB64?: string;
}

/** The quick message box (#3098): Work's box for one recipient, drawn in a
 * window of its own. The words are typed here at once and kept by the main
 * window, which sends them as Work's box does; this only shows its state
 * and tells it what the person did. For an agent whose box in Work is its
 * own composer, that state is the composer's: while it takes no prompt the
 * box says why in the composer's words, with Send off and the words kept.
 * What only Dure can do for that agent (an approval it waits for, a session
 * that ended) is the same one line, with a button that opens Dure on it.
 * As it comes up it shows what its last showing left and takes keys at
 * once; what they changed goes once the main window has answered. One press
 * of its picture button puts a picture of what the person was looking at in
 * the draft, as a file (useQuickMessagePicture.ts); the image files it took
 * in show in its file row as themselves, small. */
export function QuickMessageBox({
	session,
	shown = 0,
	opening = false,
	picture,
	onTaking,
	takesIn,
	onSendHeld,
}: {
	session: QuickMessageSession;
	/** Counts the times the box was shown: each takes the focus. */
	shown?: number;
	/** The main window has not answered for a while. */
	opening?: boolean;
	/** The system's part of the box's picture; absent, the box takes none. */
	picture?: QuickPicturePort;
	/** A picture is being taken for the draft, or that ended. */
	onTaking?(on: boolean): void;
	/** Whether the box's draft still takes what was read or taken for it:
	 * a box the person closed takes nothing more. Not said: it does. */
	takesIn?(): boolean;
	/** A Send waits for a file or a picture on its way to the draft, or
	 * that wait is over: the Send went, or will not go. */
	onSendHeld?(on: boolean): void;
}) {
	const { mirror, state } = session;
	const [picking, setPicking] = useState(false);
	const [attachError, setAttachError] = useState<string>();
	useSyncExternalStore(boxPictures.subscribe, boxPictures.version);
	const field = useRef<HTMLTextAreaElement>(null);
	/** The words the field holds: those drawn last, or typed since. */
	const fieldHolds = useRef(mirror.body);
	useLayoutEffect(() => {
		fieldHolds.current = mirror.body;
	}, [mirror.body]);
	const search = useRef<HTMLInputElement>(null);
	const fileInput = useRef<HTMLInputElement>(null);
	const recipient = state?.recipients.find((each) => each.id === mirror.to);
	const draft = mirror.to !== null && state?.chosen === mirror.to ? state.draft : null;
	const sending = draft?.sending === true;
	// The agent's own composer takes no prompt for now: it says when it does.
	const held = draft?.held;
	const failure = draft?.failure;
	const reasonId = useId();
	// While the words are on their way, what goes with them stays as shown,
	// and so does whom they go to.
	const locked = mirrorSending(mirror, state);
	// The agent's own composer takes no edit of its draft for now: neither
	// does the box, of its words or its files. Another can still be chosen.
	const fixed = locked || draft?.readOnly === true;
	// The one line under the field: an agent's own composer's, where it has
	// one to say; else, for anyone, that the words are on their way; else
	// what only Dure can do for the agent, which the composer says with Send
	// on or off, beside the way there.
	const said = held ?? (locked ? t("agents.nativeChat.reason.sending") : undefined);
	const inDure = said ? undefined : draft?.inDure;
	const line = said || inDure;
	// The main window has not said yet what the draft of the one just chosen
	// holds, or has a Send of the box to answer: no Send goes meanwhile. The
	// field takes words all the same while a choice waits (`mirrorState`).
	const waits = mirrorWaits(mirror);
	const readOnly = !state || !recipient || sending || fixed;
	// The composer takes no prompt of what the field holds: not where it said
	// so only of other words (one of Dure's own commands, typed over since).
	const holds = held !== undefined && (draft?.heldForWords === undefined || draft.heldForWords === mirror.body);
	const chips: QuickChip[] = mirrorFiles(mirror, draft?.files ?? []);
	const pickerShown = state !== undefined && !locked && (picking || mirror.to === null);
	// The one written to went away under the person's hands: the list opened
	// by itself, under keys that were meant for the field. So it is where
	// they were written to in this showing once the main window had answered
	// it, or where the person typed before it had. A list that takes the
	// place of the one the last showing left chosen, with no key typed yet,
	// is the box as the person first sees it: it opened for them.
	const meant = mirror.to !== null && (!mirrorUnanswered(mirror) || mirrorTypedUnanswered(mirror));
	const [had, setHad] = useState({ shown, to: meant });
	if (had.shown !== shown) {
		setHad({ shown, to: meant });
		// Each showing starts over: a list the person opened is closed, and one
		// that stays, nobody chosen, is drawn anew (its key, below).
		setPicking(false);
	} else if (meant && !had.to) setHad({ shown, to: true });
	const left = mirror.to === null && had.shown === shown && had.to;

	const attachments = usePromptAttachments<QuickChip>({
		attachments: chips,
		setAttachments: (next) => {
			const now = typeof next === "function" ? next(chips) : next;
			const added = now.flatMap(({ dataB64, fileName, mediaType, bytes }, at) =>
				dataB64 === undefined || chips.includes(now[at] as QuickChip) ? [] : [{ fileName, mediaType, bytes, dataB64 }],
			);
			// An image shows as itself, small, once the page has drawn it so.
			session.attach(added).forEach((id, at) => {
				const file = added[at] as (typeof added)[number];
				const mediaType = pictureMediaType(file);
				if (!mediaType) return;
				void smallPicture(file.dataB64, mediaType).then((small) => small && boxPictures.keep(id, small));
			});
			for (const chip of chips) {
				if (chip.id === undefined || now.includes(chip)) continue;
				session.detach(chip.id);
				boxPictures.drop(chip.id);
			}
		},
		scope: recipient && !fixed ? recipient.id : null,
		unavailable: recipient && !recipient.files ? t("team.notice.noFiles") : undefined,
		onError: setAttachError,
		onAttach: () => setAttachError(undefined),
		onReadyToSubmit: () => send(),
		// What was still being read or taken when the person closed the box
		// is not for its draft: the main window hears nothing from a closed
		// box, and the file would show at the next showing only to go.
		accepts: takesIn,
		keep: (payload, file) => ({ ...payload, mediaType: file.type, bytes: file.size }),
	});
	// A Send that waits for a file is on its way as far as the person sees:
	// the box's window is told while it waits, and once it went or will not.
	const sendHeld = useRef(false);
	const markHeld = () => {
		sendHeld.current = true;
		onSendHeld?.(true);
	};
	useEffect(() => {
		if (!sendHeld.current || attachments.submitHeld()) return;
		sendHeld.current = false;
		onSendHeld?.(false);
	});
	// Drawn again, as for a language that loads, it reads no file any more
	// and holds no Send for one: its window outlives it, and is told.
	const tellHeld = useRef(onSendHeld);
	tellHeld.current = onSendHeld;
	useEffect(
		() => () => {
			if (sendHeld.current) tellHeld.current?.(false);
		},
		[],
	);
	useAreaFileDrops(
		recipient?.files && !fixed
			? (dropped) => {
					field.current?.focus();
					attachments.take(dropped);
				}
			: undefined,
	);

	const pictures = useQuickMessagePicture({
		port: picture,
		shown,
		offered: recipient?.files === true,
		to: () => session.latest().to,
		attach: attachments.takeRead,
		onTaking,
	});

	const send = () => {
		const now = session.latest();
		if (readOnly || mirrorWaits(now) || now.to === null) return;
		// The box took other words and has not drawn them yet: an Enter of
		// now is no Send of words the person has not seen.
		if (fieldHolds.current !== now.body) return;
		// The composer takes no prompt. Where it said so only of the words the
		// draft held (one of Dure's own commands) and the field holds others
		// by now, they go to it with the Send, and it answers for them.
		if (held !== undefined && (draft?.heldForWords === undefined || draft.heldForWords === now.body)) return;
		// A file still being read goes with it: this comes back once it is in.
		if (attachments.deferSubmit()) return markHeld();
		// Files the box shows count, the main window's and its own on their way.
		if (!now.body.trim() && (draft?.files.length ?? 0) + now.files.length === 0) return;
		setPicking(false);
		session.send();
	};
	const pick = (chosen: QuickRecipient) => {
		if (chosen.kind === "opensInDure") return session.tell({ kind: "openInDure", id: chosen.id });
		setPicking(false);
		setAttachError(undefined);
		pictures.dismiss();
		if (chosen.id !== session.latest().to) session.choose(chosen.id);
		field.current?.focus();
	};

	// The keys are the list's search's while the list is shown, else the
	// field's: at each showing, whatever had the focus when the box hid, and
	// when the list opens or closes or the one written to changes.
	const takeKeys = useCallback(() => (search.current ?? field.current)?.focus(), []);
	useEffect(() => {
		if (shown > 0) takeKeys();
	}, [shown, mirror.to, pickerShown, takeKeys]);
	// Nor do they stay with nothing, as where what had the focus went away:
	// once the window is given the focus, or a key is pressed, with no
	// element holding it, the field or the search takes it. The key's letter
	// goes there; an Enter or a Tab does nothing, pressed on nothing. A
	// disabled button that says why keeps a press's focus but takes no letters,
	// so those go to the field too; Tab still leaves it.
	useEffect(() => {
		const onFocus = () => {
			if (document.activeElement === null || document.activeElement === document.body) takeKeys();
		};
		const onKeyDown = (event: KeyboardEvent) => {
			const letter = event.key.length === 1 && event.key !== " " && !event.metaKey && !event.ctrlKey && !event.altKey;
			if (letter && event.target instanceof Element && event.target.matches('button[aria-disabled="true"]')) return takeKeys();
			if (event.target !== document.body && event.target !== document.documentElement) return;
			takeKeys();
			if (event.key === "Enter" || event.key === "Tab") event.preventDefault();
		};
		window.addEventListener("focus", onFocus);
		window.addEventListener("keydown", onKeyDown, true);
		return () => {
			window.removeEventListener("focus", onFocus);
			window.removeEventListener("keydown", onKeyDown, true);
		};
	}, [takeKeys]);
	// Esc anywhere the field or the list did not take it closes the list,
	// then the box; one that ends an input method's composition is its own.
	const keys = useRef({ hide: session.hide, closeList: undefined as (() => void) | undefined });
	keys.current = { hide: session.hide, closeList: picking && mirror.to !== null ? () => setPicking(false) : undefined };
	useEffect(() => {
		const onKeyDown = (event: KeyboardEvent) => {
			if (event.key !== "Escape" || event.defaultPrevented || composingKey(event)) return;
			event.preventDefault();
			const { hide, closeList } = keys.current;
			if (closeList) closeList();
			else hide();
		};
		window.addEventListener("keydown", onKeyDown);
		return () => window.removeEventListener("keydown", onKeyDown);
	}, []);
	// Its file picker closed, with files or with none, the field takes the
	// keys again: the press that opened it left them on the paperclip.
	useEffect(() => {
		const picker = fileInput.current;
		const back = () => field.current?.focus();
		picker?.addEventListener("change", back);
		picker?.addEventListener("cancel", back);
		return () => {
			picker?.removeEventListener("change", back);
			picker?.removeEventListener("cancel", back);
		};
	}, []);

	const to = mirror.to;
	const quote = draft?.quote;
	const named = recipient ? t("team.composer.placeholder", { name: recipient.name }) : t("team.composer.placeholderUnnamed");
	return (
		<div data-slot="quick-message" className="flex flex-col gap-1.5">
			<ChatComposerShell
				key={`${shown}:${to}`}
				holdSubmit={() => {
					const done = attachments.holdSubmit();
					if (done) markHeld();
					return done;
				}}
				floating
				onSubmit={send}
				notices={
					<>
						{opening && !state && (
							<p role="status" className="m-0 px-2 pb-1.5 text-meta text-muted-foreground">
								{t("app.quickMessage.opening")}
							</p>
						)}
						{attachError && (
							<ChatAlert
								tone="warn"
								role="status"
								className="mb-2"
								dismiss={{ label: t("common.close"), onClick: () => setAttachError(undefined) }}
							>
								{attachError}
							</ChatAlert>
						)}
						{pictures.notice && (
							<QuickMessagePictureNotice
								notice={pictures.notice}
								onContinue={() => void pictures.ask().then(() => field.current?.focus())}
								onOpenSettings={pictures.openSettings}
								onClose={pictures.dismiss}
							/>
						)}
						{draft?.notice && to !== null && (
							<ChatAlert
								tone="warn"
								role="alert"
								className="mb-2"
								dismiss={{ label: t("common.close"), onClick: () => session.tell({ kind: "dismiss", to }) }}
							>
								<TeamNoticeText notice={draft.notice} />
							</ChatAlert>
						)}
						{failure && to !== null && (
							<ChatAlert tone={failure.over ? "neutral" : "destructive"} role="alert" className="mb-2 items-center">
								<ActionErrorText presentation={failure} />
							</ChatAlert>
						)}
					</>
				}
				to={
					<QuickMessageTo
						recipient={recipient}
						open={pickerShown}
						disabled={!state || locked}
						onToggle={() => {
							// With nobody chosen the list stays, and has the keys again:
							// the press left them on this button.
							if (to === null) takeKeys();
							else setPicking(!pickerShown);
						}}
					/>
				}
				header={
					<>
						{quote && to !== null && (
							<QuickMessageQuote
								quote={quote}
								onGo={() => session.tell({ kind: "openInDure", id: to })}
								onDrop={fixed ? undefined : () => session.tell({ kind: "unquote", to })}
							/>
						)}
						<ChatComposerAttachments
							attachments={chips}
							onRemove={fixed ? undefined : attachments.remove}
							pictureOf={(chip) => (chip.id === undefined ? undefined : boxPictures.of(chip.id))}
						/>
					</>
				}
				input={{
					ref: field,
					value: mirror.body,
					placeholder: named,
					"aria-label": named,
					// Read-only, not disabled, while it waits: the focus stays.
					readOnly,
					"aria-busy": sending || undefined,
					"aria-describedby": line ? reasonId : undefined,
					onValueChange: (body) => {
						if (readOnly) return;
						const held = fieldHolds.current;
						const now = session.latest().body;
						if (held === now) {
							fieldHolds.current = body;
							return session.write(body);
						}
						// The box took other words (the main window's, or none for
						// one just chosen) and has not drawn them yet: this key was
						// typed on the words before them. Written whole, it would
						// put those back as if typed on the new ones. Typed at their
						// end, it goes at the end of the new ones; anywhere else it
						// has no place in them, and the field is drawn as they are.
						if (body.length > held.length && body.startsWith(held)) session.write(now + body.slice(held.length));
					},
					onKeyDown: (event) => {
						// Tab goes to the list of whom to write to.
						if (event.key !== "Tab" || event.shiftKey || !state || locked) return;
						if (composingKey(event.nativeEvent)) return;
						event.preventDefault();
						setPicking(true);
					},
					...attachments.inputProps,
				}}
				controls={
					<>
						{recipient?.files && (
							<IconButton
								title={t("team.composer.attach")}
								disabled={fixed}
								onClick={() => fileInput.current?.click()}
							>
								<Paperclip aria-hidden="true" />
							</IconButton>
						)}
						{pictures.of && (
							<IconButton
								title={quickPictureLabel(pictures.of)}
								disabled={fixed || pictures.taking}
								onPointerEnter={pictures.askOf}
								onFocus={pictures.askOf}
								onClick={() => {
									setAttachError(undefined);
									// The press left the keys on the button.
									void pictures.take().then(() => field.current?.focus());
								}}
							>
								<MonitorUp aria-hidden="true" />
							</IconButton>
						)}
						{line && (
							// What is on its way moves, and is said only once it has
							// lasted: a send, as in the composer, and a draft that goes
							// to another window with its pane.
							<ChatComposerReason id={reasonId} active={fixed}>
								{line}
							</ChatComposerReason>
						)}
						{inDure && to !== null && (
							// In the line's own row: the box keeps its height.
							<Button
								type="button"
								variant="outline"
								size="xs"
								onClick={() => session.tell({ kind: "openInDure", id: to })}
							>
								{t("app.menuBar.open")}
							</Button>
						)}
					</>
				}
				action={
					<ChatComposerSendButton
						label={t("agents.chat.send")}
						disabled={readOnly || waits || holds}
						empty={!mirror.body.trim() && chips.length === 0}
					/>
				}
			/>
			<input
				ref={fileInput}
				type="file"
				multiple
				hidden
				onChange={(event) => {
					attachments.take([...(event.currentTarget.files ?? [])]);
					event.currentTarget.value = "";
				}}
			/>
			{pickerShown && state && (
				<QuickMessagePicker
					// A new list at each showing: the search empty, the first row marked.
					key={shown}
					search={search}
					recipients={state.recipients}
					chosen={to}
					unasked={left}
					onPick={pick}
					onNewAgent={() => session.tell({ kind: "newAgent" })}
					onClose={() => {
						if (to === null) return session.hide();
						setPicking(false);
						field.current?.focus();
					}}
				/>
			)}
		</div>
	);
}
