import { Paperclip } from "lucide-react";
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { ChatComposerAttachments } from "@/components/agents/chat/ChatAttachments";
import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import { ChatComposerSendButton, ChatComposerShell } from "@/components/agents/chat/ChatComposerShell";
import { usePromptAttachments } from "@/components/agents/usePromptAttachments";
import { useAreaFileDrops } from "@/components/files/FileDropArea";
import { QuickMessageQuote, QuickMessageTo } from "@/components/quickMessage/QuickMessageParts";
import { QuickMessagePicker } from "@/components/quickMessage/QuickMessagePicker";
import { TeamNoticeText } from "@/components/team/TeamNotice";
import { IconButton } from "@/components/ui/icon-button";
import { t } from "@/lib/i18n";
import {
	mirrorChoose,
	mirrorSend,
	mirrorState,
	mirrorWaits,
	mirrorWrite,
	quickMirror,
} from "@/lib/quickMessage/quickMessageMirror";
import type { QuickMessageAsk, QuickMessageState, QuickRecipient } from "@/lib/quickMessage/quickMessageProtocol";

/** How long typing gathers before its words go to the main window. */
const WRITE_MS = 100;

/** A file chip: by the main window's id once it holds it, with its bytes
 * only on the way there. */
interface QuickChip {
	id?: string;
	fileName: string;
	mediaType: string;
	bytes: number;
	dataB64?: string;
}

export interface QuickMessagePort {
	tell(ask: QuickMessageAsk): void;
	/** Hides the box: its words stay with the main window. */
	hide(): void;
}

/** The quick message box (#3098): Work's box for one recipient, drawn in a
 * window of its own. The words are typed here at once and kept by the main
 * window, which sends them as Work's box does; this only shows its state
 * and tells it what the person did. */
export function QuickMessageBox({
	me,
	state,
	port,
	shown = 0,
	opening = false,
}: {
	/** This run of the box. */
	me: string;
	/** What the main window said last; none until it answered. */
	state: QuickMessageState | undefined;
	port: QuickMessagePort;
	/** Counts the times the box was shown: each takes the focus. */
	shown?: number;
	/** The main window has not answered for a while. */
	opening?: boolean;
}) {
	const [mirror, setMirror] = useState(() => quickMirror(me));
	const latest = useRef(mirror);
	latest.current = mirror;
	const update = (next: typeof mirror) => {
		latest.current = next;
		setMirror(next);
	};
	// Before the box is drawn with it: the list is not shown for a moment
	// while the recipient is known.
	useLayoutEffect(() => {
		if (!state) return;
		const next = mirrorState(latest.current, state);
		if (!next) return;
		latest.current = next;
		setMirror(next);
	}, [state]);

	const pendingWrite = useRef<ReturnType<typeof setTimeout>>(undefined);
	const flush = useCallback(() => {
		if (pendingWrite.current === undefined) return;
		clearTimeout(pendingWrite.current);
		pendingWrite.current = undefined;
		const { seq, to, body } = latest.current;
		if (to !== null) port.tell({ kind: "write", seq, to, body });
	}, [port]);
	useEffect(() => flush, [flush]);

	const [picking, setPicking] = useState(false);
	const [attachError, setAttachError] = useState<string>();
	const field = useRef<HTMLTextAreaElement>(null);
	const fileInput = useRef<HTMLInputElement>(null);
	const recipient = state?.recipients.find((each) => each.id === mirror.to);
	const draft = mirror.to !== null && state?.chosen === mirror.to ? state.draft : null;
	const sending = draft?.sending === true;
	const readOnly = !state || !recipient || mirrorWaits(mirror) || sending;
	const chips: QuickChip[] = draft?.files ?? [];
	const pickerShown = state !== undefined && (picking || mirror.to === null);

	const attachments = usePromptAttachments<QuickChip>({
		attachments: chips,
		setAttachments: (next) => {
			const to = latest.current.to;
			const now = typeof next === "function" ? next(chips) : next;
			if (to === null) return;
			const added = now.filter((chip) => !chips.includes(chip));
			const files = added.flatMap(({ dataB64, ...chip }) => (dataB64 === undefined ? [] : [{ ...chip, dataB64 }]));
			if (files.length > 0) port.tell({ kind: "attach", to, files });
			for (const chip of chips) {
				if (chip.id !== undefined && !now.includes(chip)) port.tell({ kind: "detach", to, id: chip.id });
			}
		},
		scope: recipient?.files ? recipient.id : null,
		unavailable: recipient && !recipient.files ? t("team.notice.noFiles") : undefined,
		onError: setAttachError,
		onAttach: () => setAttachError(undefined),
		onReadyToSubmit: () => send(),
		keep: (payload, file) => ({ ...payload, mediaType: file.type, bytes: file.size }),
	});
	useAreaFileDrops(
		recipient?.files
			? (dropped) => {
					field.current?.focus();
					attachments.take(dropped);
				}
			: undefined,
	);

	const send = () => {
		const now = latest.current;
		if (readOnly || now.to === null) return;
		// A file still being read goes with it: this comes back once it is in.
		if (attachments.deferSubmit()) return;
		if (!now.body.trim() && chips.length === 0) return;
		clearTimeout(pendingWrite.current);
		pendingWrite.current = undefined;
		const next = mirrorSend(now);
		update(next);
		port.tell({ kind: "send", seq: next.seq, to: now.to, body: now.body });
	};
	const hide = () => {
		flush();
		port.hide();
	};
	const pick = (chosen: QuickRecipient) => {
		flush();
		if (chosen.kind === "opensInDure") return port.tell({ kind: "openInDure", id: chosen.id });
		setPicking(false);
		setAttachError(undefined);
		if (chosen.id === latest.current.to) return field.current?.focus();
		const next = mirrorChoose(latest.current, chosen.id);
		update(next);
		port.tell({ kind: "choose", seq: next.seq, id: chosen.id });
		field.current?.focus();
	};

	// Shown, the box takes the keys: the field, or the list while nobody is
	// chosen, which takes them itself.
	useEffect(() => {
		if (shown > 0 && mirror.to !== null) field.current?.focus();
	}, [shown, mirror.to]);
	// Hidden, the words typed go at once. Esc anywhere the field or the list
	// did not take it closes the list, then the box.
	const closeList = !picking || mirror.to === null ? undefined : () => setPicking(false);
	const keys = useRef({ hide, closeList });
	keys.current = { hide, closeList };
	useEffect(() => {
		const hidden = () => {
			if (document.visibilityState === "hidden") flush();
		};
		const onKeyDown = (event: KeyboardEvent) => {
			if (event.key !== "Escape" || event.defaultPrevented || event.isComposing) return;
			event.preventDefault();
			const { hide, closeList } = keys.current;
			if (closeList) closeList();
			else hide();
		};
		document.addEventListener("visibilitychange", hidden);
		window.addEventListener("keydown", onKeyDown);
		return () => {
			document.removeEventListener("visibilitychange", hidden);
			window.removeEventListener("keydown", onKeyDown);
		};
	}, [flush]);

	const quote = draft?.quote;
	return (
		<div data-slot="quick-message" className="flex flex-col gap-1.5">
			<ChatComposerShell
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
						{draft?.notice && mirror.to !== null && (
							<ChatAlert
								tone="warn"
								role="alert"
								className="mb-2"
								dismiss={{
									label: t("common.close"),
									onClick: () => mirror.to !== null && port.tell({ kind: "dismiss", to: mirror.to }),
								}}
							>
								<TeamNoticeText notice={draft.notice} />
							</ChatAlert>
						)}
					</>
				}
				to={
					<QuickMessageTo
						recipient={recipient}
						open={pickerShown}
						disabled={!state}
						onToggle={() => setPicking(!(pickerShown && mirror.to !== null))}
					/>
				}
				header={
					<>
						{quote && mirror.to !== null && (
							<QuickMessageQuote
								quote={quote}
								onGo={() => mirror.to !== null && port.tell({ kind: "openInDure", id: mirror.to })}
								onDrop={() => mirror.to !== null && port.tell({ kind: "unquote", to: mirror.to })}
							/>
						)}
						<ChatComposerAttachments attachments={chips} onRemove={attachments.remove} />
					</>
				}
				input={{
					ref: field,
					value: mirror.body,
					placeholder: recipient
						? t("team.composer.placeholder", { name: recipient.name })
						: t("team.composer.placeholderUnnamed"),
					"aria-label": recipient
						? t("team.composer.placeholder", { name: recipient.name })
						: t("team.composer.placeholderUnnamed"),
					// Read-only, not disabled, while it waits: the focus stays.
					readOnly,
					"aria-busy": sending || undefined,
					onValueChange: (body) => {
						if (readOnly) return;
						update(mirrorWrite(latest.current, body));
						clearTimeout(pendingWrite.current);
						pendingWrite.current = setTimeout(flush, WRITE_MS);
					},
					onKeyDown: (event) => {
						// Tab goes to the list of whom to write to.
						if (event.key === "Tab" && !event.shiftKey && state && !event.nativeEvent.isComposing) {
							event.preventDefault();
							setPicking(true);
						}
					},
					...attachments.inputProps,
				}}
				controls={
					recipient?.files && (
						<IconButton title={t("team.composer.attach")} onClick={() => fileInput.current?.click()}>
							<Paperclip aria-hidden="true" />
						</IconButton>
					)
				}
				action={
					<ChatComposerSendButton
						label={t("agents.chat.send")}
						disabled={readOnly || (!mirror.body.trim() && chips.length === 0)}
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
					recipients={state.recipients}
					chosen={mirror.to}
					focusKey={shown}
					onPick={pick}
					onNewAgent={() => {
						flush();
						port.tell({ kind: "newAgent" });
					}}
					onClose={() => {
						if (mirror.to === null) return hide();
						setPicking(false);
						field.current?.focus();
					}}
				/>
			)}
		</div>
	);
}
