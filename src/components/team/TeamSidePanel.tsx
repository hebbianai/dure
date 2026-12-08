import { ArrowLeft, X } from "lucide-react";
import { type ReactNode, useEffect, useRef } from "react";
import { IconButton } from "@/components/ui/icon-button";
import { t } from "@/lib/i18n";

/** The one panel beside a conversation: a thread or the member list. Where
 * both columns fit, it stands beside the conversation and closes with ×.
 * Narrower, it takes the conversation's place and leads back to it; no
 * column is ever clipped under the other. The conversation hides itself on
 * the same container width (`PANEL_REPLACES_CONVERSATION`). */
export function TeamSidePanel({
	title,
	context,
	backLabel,
	onClose,
	children,
}: {
	title: string;
	/** Where it belongs, when nothing inside it says so. */
	context?: string;
	/** Names the conversation the back control returns to. */
	backLabel: string;
	onClose(): void;
	children: ReactNode;
}) {
	// Opening it moves focus into it, so nothing keeps focus on a control
	// the panel now covers; closing returns focus to whoever opened it.
	const heading = useRef<HTMLHeadingElement>(null);
	useEffect(() => {
		heading.current?.focus();
	}, []);
	return (
		<aside
			aria-label={title}
			className="flex min-h-0 w-[22rem] shrink-0 flex-col border-l border-glass-hairline @max-3xl/channels:w-full @max-3xl/channels:border-l-0"
		>
			<header className="flex h-10 shrink-0 items-center gap-2 pr-2 pl-4 @max-3xl/channels:pl-2">
				<IconButton
					title={backLabel}
					className="hidden @max-3xl/channels:flex"
					onClick={onClose}
				>
					<ArrowLeft aria-hidden="true" />
				</IconButton>
				<h2
					ref={heading}
					tabIndex={-1}
					className="m-0 shrink-0 text-xs font-medium text-foreground outline-none"
				>
					{title}
				</h2>
				{context && (
					<span className="min-w-0 truncate text-meta text-muted-foreground">{context}</span>
				)}
				<IconButton
					title={t("common.close")}
					className="ml-auto @max-3xl/channels:hidden"
					onClick={onClose}
				>
					<X aria-hidden="true" />
				</IconButton>
			</header>
			{children}
		</aside>
	);
}

/** The conversation's own class for the width where an open panel takes its
 * place. */
export const PANEL_REPLACES_CONVERSATION = "@max-3xl/channels:hidden";
