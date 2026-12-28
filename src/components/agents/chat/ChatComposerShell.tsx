import { ArrowUp } from "lucide-react";
import { type ComponentProps, Fragment, type KeyboardEvent, type ReactNode, useEffect, useRef, useState } from "react";
import type { ChatColumnLayout } from "@/components/agents/chat/AgentChatVirtualTimeline";
import { ChatComposerDictationButton, ChatComposerDictationLine } from "@/components/agents/chat/ChatComposerDictation";
import { useComposerPlace } from "@/components/agents/chat/useComposerPlace";
import { useDictation } from "@/components/agents/chat/useDictation";
import { Button } from "@/components/ui/button";
import { DureLoader } from "@/components/ui/dure-loader";
import { TextShimmer } from "@/components/ui/text-shimmer";
import { Textarea } from "@/components/ui/textarea";
import { useShownToPerson } from "@/components/workspace/PaneShownContext";
import { t } from "@/lib/i18n";
import { noteUserInput } from "@/lib/scheduling/interactionSignals";
import type { MicrophonePhase } from "@/lib/dictation/dictationProvider";
import { withDictation } from "@/lib/dictation/dictationText";
import { CHAT_GLASS_SURFACE } from "@/lib/ui/chatGlassSurface";
import { composingKey } from "@/lib/ui/imeComposition";
import { FLOATING_DARK_EDGE_CLASS, OPAQUE_SURFACE_CLASS } from "@/lib/ui/menuSurface";
import { cn } from "@/lib/utils";

type ChatComposerInputProps = Omit<
	ComponentProps<"textarea">,
	| "value"
	| "onChange"
	| "onKeyDown"
	| "rows"
	| "className"
> & {
	value: string;
	onValueChange(value: string): void;
	/** Runs before the shell's own keys; `preventDefault()` claims the key
	 * (a command palette taking Enter, arrows or Escape). */
	onKeyDown?(event: KeyboardEvent<HTMLTextAreaElement>): void;
};

/** What no notice of the app covers while its Space is on screen: the
 * composer, and the bars with controls that sit right above it. */
export function KeptClear({ className, children }: { className?: string; children: ReactNode }) {
	const ref = useComposerPlace();
	return (
		<div ref={ref} className={className}>
			{children}
		</div>
	);
}

/** Where the composer sits in the chat: what takes its place sits here too. */
export function ChatComposerPlace({ children }: { children: ReactNode }) {
	return <KeptClear className="px-2 pt-0.5 pb-2 @2xl/chat:px-3 @2xl/chat:pb-3">{children}</KeptClear>;
}

/** The composer's glass box, worn too by what takes its place. */
export const CHAT_COMPOSER_BOX = `flex flex-col gap-0.5 rounded-xl px-2 py-1.5 backdrop-blur-xl @2xl/chat:rounded-2xl @2xl/chat:px-2.5 ${CHAT_GLASS_SURFACE}`;
/** The same box on its own over any app (the quick message box, #3098):
 * nothing of the app is behind it to show through, so it is the pane's
 * opaque surface, lifted as a menu is, with a lighter edge in dark. */
const CHAT_COMPOSER_FLOATING_BOX = `flex flex-col gap-0.5 rounded-2xl border border-glass-hairline px-2.5 py-1.5 shadow-menu ${FLOATING_DARK_EDGE_CLASS} ${OPAQUE_SURFACE_CLASS}`;

/** The floating glass composer every agent chat shares: notices above the
 * box, optional rows inside it (queue, attachments), a single-line
 * auto-growing input and a control row with the primary action on the
 * right. Enter submits; Shift+Enter and IME composition insert a newline.
 * Callers own the draft, the submission and what each control does. The
 * microphone beside the action is the shell's own: what is dictated goes to
 * the end of the draft, through the same `onValueChange` as typing. */
export function ChatComposerShell({
	onSubmit,
	onMicrophone,
	notices,
	popover,
	header,
	to,
	input,
	controls,
	besideAction,
	action,
	below,
	layout = "centered",
	floating = false,
}: {
	onSubmit(): void;
	/** Called when the composer's microphone opens, starts listening, or stops. */
	onMicrophone?(phase: MicrophonePhase): void;
	/** The same column as the timeline above it. */
	layout?: ChatColumnLayout;
	notices?: ReactNode;
	/** Floats above the input box (a command palette); it sits outside the
	 * box's backdrop filter so its own glass blurs the transcript. */
	popover?: ReactNode;
	header?: ReactNode;
	/** Recipient controls inside the same box, before attachments and the note. */
	to?: ReactNode;
	input: ChatComposerInputProps;
	controls?: ReactNode;
	besideAction?: ReactNode;
	action: ReactNode;
	/** A quiet line under the box. */
	below?: ReactNode;
	/** The box alone in a window of its own, with no chat around it. */
	floating?: boolean;
}) {
	const { value, onValueChange, onKeyDown, ...textarea } = input;
	const Place = floating ? Fragment : ChatComposerPlace;
	// What was said is added to the draft as it is when the reading ends, not
	// as it was when the recording began.
	const draft = useRef(value);
	draft.current = value;
	const locked = Boolean(textarea.disabled || textarea.readOnly);
	const dictation = useDictation({
		onScreen: useShownToPerson(),
		locked,
		onMicrophone,
		onText: (said) => {
			noteUserInput();
			onValueChange(withDictation(draft.current, said));
		},
	});
	const stopOnEscape = (event: KeyboardEvent<HTMLElement>) => {
		if (event.key !== "Escape" || event.defaultPrevented || !dictation.cancellable) return;
		event.preventDefault();
		dictation.cancel();
	};
	return (
		<Place>
			{/* `w-full`: directly inside a flex column, as in the quick message box,
			    the centring margins alone would make it as wide as its words. */}
			<div className={layout === "centered" ? "mx-auto w-full max-w-3xl" : undefined}>
				{/* Above the form: a notice may hold a form of its own, such as a
				    question card's answers. */}
				{notices}
				<form
					data-slot="chat-composer"
					className="relative"
					onSubmit={(event) => {
						event.preventDefault();
						onSubmit();
					}}
					// From any control of the box: its microphone has the focus when
					// it was pressed with the keyboard.
					onKeyDown={stopOnEscape}
				>
					{popover && (
						<KeptClear className="absolute inset-x-0 bottom-full z-20 mb-1.5">{popover}</KeptClear>
					)}
					<div
						className={
							floating
								? CHAT_COMPOSER_FLOATING_BOX
								: cn(CHAT_COMPOSER_BOX, "transition-shadow duration-150 focus-within:shadow-menu")
						}
					>
						{to}
						{header}
						<ChatComposerDictationLine dictation={dictation} />
						{/* The grid mirror owns intrinsic height without a geometry read;
						    the sentinel preserves an empty trailing line. */}
						<div className="grid min-w-0">
							<div
								aria-hidden="true"
								className="invisible col-start-1 row-start-1 max-h-40 min-h-7 overflow-x-hidden overflow-y-auto whitespace-pre-wrap break-words px-1 py-1 text-[length:inherit]"
							>
								{`${value}\u200b`}
							</div>
							<Textarea
								rows={1}
								value={value}
								onChange={(event) => {
									noteUserInput();
									onValueChange(event.target.value);
								}}
								onKeyDown={(event) => {
									// Before the caller's own Escape, which may close the box.
									stopOnEscape(event);
									if (event.defaultPrevented) return;
									onKeyDown?.(event);
									if (event.defaultPrevented) return;
									if (event.key === "Enter" && !event.shiftKey && !composingKey(event.nativeEvent)) {
										event.preventDefault();
										onSubmit();
									}
								}}
								placeholder={t("agents.chat.composerPlaceholder")}
								aria-label={t("agents.chat.composerLabel")}
								className="col-start-1 row-start-1 h-full max-h-40 min-h-7 resize-none overflow-y-auto border-0 bg-transparent px-1 py-1 text-[length:inherit] shadow-none focus-visible:ring-0 dark:bg-transparent dark:disabled:bg-transparent"
								{...textarea}
							/>
						</div>
						{/* Wrap instead of truncating: in a narrow pane three pills
						    squeezed onto one line all cut mid-word ("Reasoning
						    effo…"), which read as broken UI (user report
						    2026-08-31). Only the controls wrap: the action stays
						    beside their last line instead of on a line alone. */}
						<div className="flex min-w-0 items-center">
							<div className="flex min-w-0 flex-1 flex-wrap items-center gap-0.5">
								{controls}
							</div>
							<div className="flex shrink-0 items-center gap-1 self-end pl-2">
								{besideAction}
								<ChatComposerDictationButton dictation={dictation} disabled={locked} />
								{action}
							</div>
						</div>
					</div>
				</form>
				{below}
			</div>
		</Place>
	);
}

/** How long a line that moves waits before it shows. What is on its way is
 * most often there sooner, and a line shown for that moment only flashes.
 * A second: on a busy computer the quick message box was seen to stay up
 * for more than half of one after a send that had already arrived. */
export const CHAT_COMPOSER_REASON_SHOW_MS = 1_000;

/** A composer's one quiet line in its control row: why it takes no message
 * now. It moves only while `active`, and one that comes up moving shows only
 * once it has lasted (`CHAT_COMPOSER_REASON_SHOW_MS`) in a page somebody
 * sees: a moving line goes when its page is hidden, so none is left over
 * for when the page is next shown, and counts anew once the page is seen. A
 * line that stands shows at once, and one that is shown stays as it starts
 * to move or its words change. A state is read whole: it keeps its one-line
 * width, so where the controls leave too little room for all of it, it
 * takes the next line and wraps only there. */
export function ChatComposerReason({
	id,
	active = false,
	children,
}: {
	id?: string;
	active?: boolean;
	children: string;
}) {
	const [shown, setShown] = useState(!active);
	if (!shown && !active) setShown(true);
	useEffect(() => {
		if (!active) return;
		let timer: ReturnType<typeof setTimeout> | undefined;
		const wait = () => {
			clearTimeout(timer);
			timer = undefined;
			if (document.hidden) setShown(false);
			else timer = setTimeout(() => setShown(true), CHAT_COMPOSER_REASON_SHOW_MS);
		};
		wait();
		document.addEventListener("visibilitychange", wait);
		return () => {
			clearTimeout(timer);
			document.removeEventListener("visibilitychange", wait);
		};
	}, [active]);
	if (!shown) return null;
	return (
		<TextShimmer
			id={id}
			role="status"
			active={active}
			className="min-w-0 flex-auto break-words pl-1 text-[0.85em] text-muted-foreground"
		>
			{children}
		</TextShimmer>
	);
}

export function ChatComposerSendButton({
	disabled,
	label,
	busy = false,
}: {
	disabled: boolean;
	label?: string;
	busy?: boolean;
}) {
	return (
		<Button
			type="submit"
			size="icon-sm"
			className="rounded-full"
			title={label ?? t("agents.chat.send")}
			disabled={disabled}
			aria-busy={busy || undefined}
		>
			{busy ? <DureLoader decorative /> : <ArrowUp aria-hidden="true" />}
		</Button>
	);
}
