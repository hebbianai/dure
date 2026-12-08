import { X } from "lucide-react";
import type { ReactNode } from "react";
import { IconButton } from "@/components/ui/icon-button";
import { t } from "@/lib/i18n";

/** The one panel beside a conversation: a thread or the member list. It
 * names what it shows and where, and closes. */
export function TeamSidePanel({
	title,
	context,
	onClose,
	children,
}: {
	title: string;
	/** Where it belongs, such as the channel's name. */
	context?: string;
	onClose(): void;
	children: ReactNode;
}) {
	return (
		<aside
			aria-label={title}
			className="flex min-h-0 w-[22rem] shrink-0 flex-col border-l border-glass-hairline @max-3xl/channels:absolute @max-3xl/channels:bg-glass-pane @max-3xl/channels:inset-y-0 @max-3xl/channels:right-0 @max-3xl/channels:z-20 @max-3xl/channels:shadow-sheet"
		>
			<header className="flex h-10 shrink-0 items-center gap-2 pr-2 pl-4">
				<h2 className="m-0 shrink-0 text-xs font-medium text-foreground">{title}</h2>
				{context && (
					<span className="min-w-0 truncate text-meta text-muted-foreground">{context}</span>
				)}
				<IconButton title={t("common.close")} className="ml-auto" onClick={onClose}>
					<X aria-hidden="true" />
				</IconButton>
			</header>
			{children}
		</aside>
	);
}
