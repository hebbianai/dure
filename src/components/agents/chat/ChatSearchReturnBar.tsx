import { ArrowLeft, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { DureLoader } from "@/components/ui/dure-loader";
import { IconButton } from "@/components/ui/icon-button";
import { t } from "@/lib/i18n";
import { openNativeSearch } from "@/lib/search/nativeSearchBus";

/** Quiet return strip shown at the top of a Chat transcript after opening a
 * message search result: lets the person return to their search query and
 * place in the results with one click. */
export function ChatSearchReturnBar({
	query,
	jumping,
	onDismiss,
}: {
	query: string;
	jumping: boolean;
	onDismiss(): void;
}) {
	return (
		<div
			data-slot="chat-search-return-bar"
			className="flex shrink-0 items-center justify-between gap-2 border-b border-glass-hairline bg-glass-tint-hover/40 px-3 py-1.5 text-xs"
		>
			<div className="flex min-w-0 items-center gap-2">
				<Button
					type="button"
					variant="ghost"
					size="xs"
					className="h-6 gap-1.5 px-2 text-xs"
					onClick={() => openNativeSearch("", { restoreMessageSearch: true })}
				>
					<ArrowLeft aria-hidden="true" className="size-3.5" />
					<span>{t("search.message.backToResults")}</span>
				</Button>
				{query && (
					<span className="truncate text-[11px] text-muted-foreground">
						{query}
					</span>
				)}
				{jumping && (
					<span
						role="status"
						className="flex shrink-0 items-center gap-1 text-[11px] text-muted-foreground"
					>
						<DureLoader size={12} />
						{t("search.message.locating")}
					</span>
				)}
			</div>
			<IconButton
				title={t("common.close")}
				className="size-5 shrink-0 text-muted-foreground"
				onClick={onDismiss}
			>
				<X aria-hidden="true" className="size-3" />
			</IconButton>
		</div>
	);
}
