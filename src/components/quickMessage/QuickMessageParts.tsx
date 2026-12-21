import { ChevronDown, Reply, X } from "lucide-react";
import type { CSSProperties, ReactNode, Ref } from "react";
import { AgentActivityGlyph } from "@/components/agents/AgentActivityGlyph";
import { TeamMessageQuote } from "@/components/team/TeamMessageQuote";
import { IconButton } from "@/components/ui/icon-button";
import { t } from "@/lib/i18n";
import type { QuickQuote, QuickRecipient } from "@/lib/quickMessage/quickMessageProtocol";
import { rowMarkState } from "@/lib/work/conversationList";

/** The quick message box's page: the box at its whole height, which
 * `content` measures for the window, in a page that scrolls when the window
 * is shorter than the box, as on a small display that has no room for it.
 * Send and the list's last rows stay in reach. */
export function QuickMessageFrame({
	content,
	style,
	children,
}: {
	content?: Ref<HTMLDivElement>;
	style?: CSSProperties;
	children: ReactNode;
}) {
	return (
		<div data-slot="quick-message-frame" className="h-full overflow-y-auto overscroll-none">
			{/* Room around the box for its shadow. */}
			<div ref={content} className="p-3 text-foreground" style={style}>
				{children}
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
