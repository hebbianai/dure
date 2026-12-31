import { ArrowUp } from "lucide-react";
import { type ComponentProps, createContext, Fragment, type KeyboardEvent, type ReactNode, useContext, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { ChatColumnLayout } from "@/components/agents/chat/AgentChatVirtualTimeline";
import { ChatComposerDictationButton, ChatComposerDictationLine } from "@/components/agents/chat/ChatComposerDictation";
import { useComposerPlace } from "@/components/agents/chat/useComposerPlace";
import { useDictatedDraft } from "@/components/agents/chat/useDictatedDraft";
import { Button } from "@/components/ui/button";
import { DureLoader } from "@/components/ui/dure-loader";
import { TextShimmer } from "@/components/ui/text-shimmer";
import { Textarea } from "@/components/ui/textarea";
import { pillNeedsLine } from "@/lib/agents/launchMenu";
import { t } from "@/lib/i18n";
import { dispatchCatalogShortcut } from "@/lib/settings/catalogShortcuts";
import { CHAT_GLASS_SURFACE } from "@/lib/ui/chatGlassSurface";
import { composingKey } from "@/lib/ui/imeComposition";
import { FLOATING_DARK_EDGE_CLASS, OPAQUE_SURFACE_CLASS } from "@/lib/ui/menuSurface";
import { cn } from "@/lib/utils";

const Dictating = createContext(false);

/** An explicit request to write in the box, once it is ready for input. */
export const ComposerFocus = createContext<((field: HTMLTextAreaElement) => void) | undefined>(undefined);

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
	/** For pickers editing the stored text, without the speech overlay. */
	onDraftCaret?(at: number, speechBefore: number): void;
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
 * microphone beside the action is the shell's own: what is dictated follows
 * the cursor and joins the saved draft on Stop. */
export function ChatComposerShell({
	onSubmit,
	holdSubmit,
	notices,
	popover,
	header,
	to,
	input,
	controls,
	launch,
	besideAction,
	action,
	below,
	layout = "centered",
	floating = false,
}: {
	onSubmit(): void;
	holdSubmit?(): ((ok: boolean) => void) | undefined;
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
	launch?: ReactNode;
	besideAction?: ReactNode;
	action: ReactNode;
	/** A quiet line under the box. */
	below?: ReactNode;
	/** The box alone in a window of its own, with no chat around it. */
	floating?: boolean;
}) {
	const { value, onValueChange, onDraftCaret, onKeyDown, ...textarea } = input;
	const Place = floating ? Fragment : ChatComposerPlace;
	const locked = Boolean(textarea.disabled || textarea.readOnly);
	const { ref, ...field } = textarea;
	const draft = useDictatedDraft({ value, onValueChange, onDraftCaret, onSubmit, holdSubmit, locked, inputRef: ref });
	const { dictation } = draft;
	const focus = useContext(ComposerFocus);
	useEffect(() => {
		if (!locked && draft.field.current) focus?.(draft.field.current);
	}, [focus, locked, draft.field]);
	const mirror = useRef<HTMLDivElement>(null);
	const preview = draft.parts?.some((p) => p.kind === "provisional");
	const stopOnEscape = (event: KeyboardEvent<HTMLElement>) => {
		if (event.key !== "Escape" || event.defaultPrevented || composingKey(event.nativeEvent) || !dictation.cancellable) return;
		event.preventDefault();
		dictation.cancel();
	};
	// A binding such as Ctrl+Enter still belongs to the microphone while
	// the last words are arriving. Never let it fall through to Send.
	const dictate = (event: KeyboardEvent<HTMLTextAreaElement>) =>
		dictation.available && dispatchCatalogShortcut(event.nativeEvent, [{
			id: "toggle-dictation",
			run: () => { if (dictation.canToggle) dictation.toggle(); },
			yieldTo: [],
			ignoreRepeat: true,
		}]);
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
					// A held shortcut can lose its modifier or move focus to
					// Download. Sending and confirming both need a fresh press.
					onKeyDownCapture={(event) => {
						if (!event.repeat || composingKey(event.nativeEvent)) return;
						const enter = event.key === "Enter";
						const submit = enter && !event.shiftKey && event.target === draft.field.current;
						const press = (enter || event.key === " ") && (event.target as Element).closest("button");
						if (!submit && !press) return;
						event.preventDefault();
						event.stopPropagation();
					}}
					onSubmit={(event) => {
						event.preventDefault();
						draft.submit();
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
						<div className="sr-only" aria-live="polite" aria-atomic="true">
							{draft.announcement && <span key={draft.announcement.id}>{draft.announcement.text}</span>}
						</div>
						{/* The grid mirror owns intrinsic height without a geometry read;
						    the sentinel preserves an empty trailing line. */}
						<div className="grid min-w-0">
							<div
								aria-hidden="true"
								ref={mirror}
								className={cn("pointer-events-none col-start-1 row-start-1 max-h-40 min-h-7 overflow-hidden whitespace-pre-wrap break-words px-1 py-1 text-[length:inherit]", !preview && "invisible")}
							>
								{preview ? draft.parts?.map((part, i) => (
									<span key={i} className={part.kind === "provisional" ? "text-muted-foreground" : undefined}>{part.text}</span>
								)) : draft.value}
								{"\u200b"}
							</div>
							<Textarea
								rows={1}
								ref={draft.field}
								value={draft.value}
								onChange={(event) => draft.change(event.target.value, event.target.selectionStart)}
								placeholder={t("agents.chat.composerPlaceholder")}
								aria-label={t("agents.chat.composerLabel")}
								{...field}
								onSelect={(event) => {
									draft.reportCaret();
									field.onSelect?.(event);
								}}
								onCompositionStart={(event) => {
									draft.setComposing(true);
									field.onCompositionStart?.(event);
								}}
								onCompositionEnd={(event) => {
									draft.setComposing(false);
									field.onCompositionEnd?.(event);
								}}
								onScroll={(event) => {
									field.onScroll?.(event);
									if (mirror.current) mirror.current.scrollTop = event.currentTarget.scrollTop;
								}}
								onKeyDown={(event) => {
									if (composingKey(event.nativeEvent)) return;
									// Before the caller's own Escape, which may close the box.
									stopOnEscape(event);
									if (event.defaultPrevented) return;
									if (dictate(event)) return event.stopPropagation();
									onKeyDown?.(event);
									if (event.defaultPrevented) return;
									if (event.key === "Enter" && !event.shiftKey) {
										event.preventDefault();
										draft.submit();
									}
								}}
								className={cn("col-start-1 row-start-1 h-full max-h-40 min-h-7 resize-none overflow-y-auto border-0 bg-transparent px-1 py-1 text-[length:inherit] shadow-none focus-visible:ring-0 dark:bg-transparent dark:disabled:bg-transparent", preview && "text-transparent caret-foreground transition-none")}
							/>
						</div>
						<ComposerBar controls={controls} launch={launch}>
							<div className="flex shrink-0 items-center gap-1 self-end pl-2">
								{besideAction}
								<ChatComposerDictationButton dictation={dictation} />
								<Dictating value={dictation.cancellable}>{action}</Dictating>
							</div>
						</ComposerBar>
					</div>
				</form>
				{below}
			</div>
		</Place>
	);
}

/** Measure the actual controls, including translated words and any overrides.
 * Keep the same trigger mounted across a resize so its menu keeps focus. */
function ComposerBar({ controls, launch, children }: {
	controls?: ReactNode;
	launch?: ReactNode;
	children: ReactNode;
}) {
	const bar = useRef<HTMLDivElement>(null);
	const [stacked, setStacked] = useState(false);
	const hasLaunch = Boolean(launch);
	useLayoutEffect(() => {
		const row = bar.current;
		if (!row || !hasLaunch) return;
		const [before, launchSlot, actions] = [...row.children] as HTMLElement[];
		const pill = launchSlot.firstElementChild as HTMLElement;
		const measure = () => {
			setStacked(pillNeedsLine(row.clientWidth, pill.offsetWidth, before.offsetWidth + actions.offsetWidth));
		};
		measure();
		if (typeof ResizeObserver === "undefined") return;
		const observer = new ResizeObserver(measure);
		for (const element of [row, before, pill, actions]) observer.observe(element);
		return () => observer.disconnect();
	}, [hasLaunch]);
	return (
		<div ref={bar} className={cn("flex min-w-0 items-center", hasLaunch && "flex-wrap gap-y-1")}>
			<div className={cn("flex min-w-0 flex-wrap items-center gap-0.5", hasLaunch ? "mr-auto" : "flex-1")}>
				{controls}
			</div>
			{hasLaunch && (
				<div className={cn("max-w-full", stacked && "order-first basis-full")}>
					<div className="w-fit max-w-full">{launch}</div>
				</div>
			)}
			{children}
		</div>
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
	empty = false,
	label,
	busy = false,
}: {
	disabled: boolean;
	empty?: boolean;
	label?: string;
	busy?: boolean;
}) {
	const dictating = useContext(Dictating);
	return (
		<Button
			type="submit"
			size="icon-sm"
			className="rounded-full"
			title={label ?? t("agents.chat.send")}
			disabled={disabled || (empty && !dictating)}
			aria-busy={busy || undefined}
		>
			{busy ? <DureLoader decorative /> : <ArrowUp aria-hidden="true" />}
		</Button>
	);
}
