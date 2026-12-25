import { ChevronDown, Reply, X } from "lucide-react";
import type { CSSProperties, ReactNode, Ref } from "react";
import { AgentActivityGlyph } from "@/components/agents/AgentActivityGlyph";
import { ChatAlert } from "@/components/agents/chat/ChatAlert";
import { TeamMessageQuote } from "@/components/team/TeamMessageQuote";
import { Button } from "@/components/ui/button";
import { IconButton } from "@/components/ui/icon-button";
import { TooltipRoom } from "@/components/ui/tooltip";
import { t } from "@/lib/i18n";
import type { QuickPictureOf, QuickPictureRefusal } from "@/lib/quickMessage/quickMessagePicture";
import type { QuickQuote, QuickRecipient } from "@/lib/quickMessage/quickMessageProtocol";
import { OPAQUE_SURFACE_CLASS } from "@/lib/ui/menuSurface";
import { cn } from "@/lib/utils";
import { rowMarkState } from "@/lib/work/conversationList";

/** The room around the box: see `QuickMessageFrame`. The native side makes
 * the window 56 px wider than the box for it (`ROOM` in quick_message.rs). */
const QUICK_MESSAGE_ROOM = "px-7 pt-5 pb-10";
/** Its `px-7`, which the box's tooltips keep out of. */
const QUICK_MESSAGE_ROOM_SIDE = 28;
/** The opaque box draws no shadow: the window's edge would cut it, and
 * between the box and its list it would show as a grey band. The card and
 * the list take theirs from `shadow-menu`, which reads this token. */
const QUICK_MESSAGE_NO_SHADOW = "[--glass-shadow-menu:0_0_transparent]";
/** Nor does the box where WebKitGTK draws without the graphics card
 * (`markMissingBackdropBlur`): it draws a see-through part again over what was
 * there, so the shadow grew darker each time, to black. The box keeps its
 * line. */
const QUICK_MESSAGE_NO_SHADOW_REDRAWN =
	"in-data-[backdrop-blur=none]:[--glass-shadow-menu:0_0_transparent]";

/** The quick message box's page: the box at its whole height, which
 * `content` measures for the window, in a page that scrolls when the window
 * is shorter than the box, as on a small display that has no room for it.
 * Send and the list's last rows stay in reach.
 *
 * Around the box the window is see-through, with room for the whole of the
 * box's shadow (`--glass-shadow-menu` reaches 18 px up, 28 px to the sides
 * and 38 px down): cut at the window's edge, a shadow shows that edge as a
 * line. A press there is a press outside the box, which closes it: the
 * window takes the press, so the app below never gets it. `opaque`: the
 * desktop draws no see-through windows, so the window is the pane's surface
 * to its edge, with no room to press and no shadow. */
export function QuickMessageFrame({
	content,
	style,
	opaque = false,
	onPressOutside,
	children,
}: {
	content?: Ref<HTMLDivElement>;
	style?: CSSProperties;
	opaque?: boolean;
	onPressOutside?(): void;
	children: ReactNode;
}) {
	return (
		<div
			data-slot="quick-message-frame"
			className={cn(
				"h-full overflow-y-auto overscroll-none",
				QUICK_MESSAGE_NO_SHADOW_REDRAWN,
				opaque && OPAQUE_SURFACE_CLASS,
				opaque && QUICK_MESSAGE_NO_SHADOW,
			)}
		>
			<div
				ref={content}
				data-slot="quick-message-room"
				className={cn("text-foreground", !opaque && QUICK_MESSAGE_ROOM)}
				style={style}
				onPointerDown={(event) => {
					// The room itself, not the box in it; the page's scrollbar is the
					// frame's, not the room's.
					if (event.button === 0 && event.target === event.currentTarget) onPressOutside?.();
				}}
			>
				<TooltipRoom value={opaque ? 0 : QUICK_MESSAGE_ROOM_SIDE}>{children}</TooltipRoom>
			</div>
		</div>
	);
}

/** Whom the quick message box writes to, by name before Send, as Work's New
 * box says it: a press or Tab opens the list to pick another. */
export function QuickMessageTo({
	recipient,
	open,
	disabled,
	onToggle,
}: {
	recipient: QuickRecipient | undefined;
	open: boolean;
	disabled: boolean;
	onToggle(): void;
}) {
	return (
		<div className="flex min-w-0 items-center gap-2 px-1 pb-1 text-xs">
			<span className="shrink-0 text-muted-foreground">{t("work.new.to")}</span>
			<button
				type="button"
				aria-haspopup="listbox"
				aria-expanded={open}
				disabled={disabled}
				onClick={onToggle}
				className="flex min-w-0 items-center gap-1 rounded-md px-1 py-1 hover:bg-glass-tint-hover disabled:opacity-60"
			>
				{recipient ? (
					<>
						<AgentActivityGlyph
							agent
							size={14}
							provider={recipient.provider}
							activity={rowMarkState(recipient.waits, undefined)}
							className="h-4 items-center"
						/>
						<span className="min-w-0 truncate">{recipient.name}</span>
					</>
				) : (
					<span className="text-muted-foreground">{t("app.quickMessage.chooseAgent")}</span>
				)}
				<ChevronDown aria-hidden="true" className="size-3 shrink-0" />
			</button>
		</div>
	);
}

/** The message the draft answers, as Work's box shows it, with the same way
 * to let it go: nothing goes with the words that the box doesn't show. */
export function QuickMessageQuote({
	quote,
	onGo,
	onDrop,
}: {
	quote: QuickQuote;
	/** Opens the conversation in Work. */
	onGo(): void;
	/** Lets it go; none while the words are on their way. */
	onDrop?: () => void;
}) {
	return (
		<div data-slot="team-reply-to" className="mb-1 flex min-w-0 items-center gap-1.5 pl-1">
			<Reply role="img" aria-label={t("team.message.answer")} className="size-3.5 shrink-0 text-muted-foreground" />
			<TeamMessageQuote
				quote={quote.is === "words" ? { is: "words", seq: 0, author: "", words: quote.words } : quote}
				authorName={quote.is === "words" ? quote.name : undefined}
				onGo={onGo}
				className="flex-1 border-l-0 pl-0"
			/>
			{onDrop && (
				<IconButton title={t("team.composer.replyDrop")} className="size-5 shrink-0" onClick={onDrop}>
					<X aria-hidden="true" />
				</IconButton>
			)}
		</div>
	);
}

/** What the box's picture button says it takes: the window in front by its
 * app's name, where the system gave one, or the screen. */
export function quickPictureLabel(of: QuickPictureOf): string {
	if (of.kind === "screen") return t("app.quickMessage.picture.ofScreen");
	return of.app ? t("app.quickMessage.picture.ofApp", { app: of.app }) : t("app.quickMessage.picture.ofWindow");
}

/** Why the box took no picture, with the way on. Before the system asks the
 * person, the line says that it will and what for, and is no warning; the
 * press on it has the system ask. Once it was asked, the line says where
 * the person turns it on, and the press opens the system's settings there. */
export function QuickMessagePictureNotice({
	notice,
	onContinue,
	onOpenSettings,
	onClose,
}: {
	notice: QuickPictureRefusal;
	onContinue(): void;
	onOpenSettings(): void;
	onClose(): void;
}) {
	const before = notice === "notAsked";
	return (
		<ChatAlert
			tone={before ? "neutral" : "warn"}
			role="status"
			className="mb-2 items-center"
			action={
				notice !== "failed" && (
					<Button type="button" variant="outline" size="xs" onClick={before ? onContinue : onOpenSettings}>
						{before ? t("app.quickMessage.picture.continue") : t("app.quickMessage.picture.openSystemSettings")}
					</Button>
				)
			}
			dismiss={{ label: t("common.close"), onClick: onClose }}
		>
			{t(`app.quickMessage.picture.${notice}`)}
		</ChatAlert>
	);
}
