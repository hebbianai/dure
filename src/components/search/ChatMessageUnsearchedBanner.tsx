import { AlertCircle } from "lucide-react";
import { t } from "@/lib/i18n";
import type { ChatMessageUnsearchedNotice } from "@/lib/search/chatMessageSearchStore";

function noticeLabel(notice: ChatMessageUnsearchedNotice): string {
	switch (notice.reason) {
		case "unreachable":
			return t("search.message.unsearched.unreachable", {
				computer: notice.label,
			});
		case "unsupported":
			return t("search.message.unsearched.unsupported", {
				computer: notice.label,
			});
		case "no_backend":
			return t("search.message.unsearched.noBackend", {
				computer: notice.label,
			});
		case "terminal_only":
			return t("search.message.unsearched.terminalOnly", {
				count: notice.count ?? 1,
			});
		case "incomplete_history":
			return t("search.message.unsearched.incompleteHistory", {
				count: notice.count ?? 1,
			});
		case "inaccessible":
			return t("search.message.unsearched.inaccessible", {
				count: notice.count ?? 1,
			});
	}
}

/** Tells the person which computers or conversation histories could not be
 * searched alongside the results that were found. */
export function ChatMessageUnsearchedBanner({
	notices,
}: {
	notices: readonly ChatMessageUnsearchedNotice[];
}) {
	if (notices.length === 0) return null;
	return (
		<div
			role="status"
			data-slot="chat-message-unsearched-banner"
			className="flex items-start gap-2 border-b border-border/70 bg-muted/35 px-4 py-1.5 text-[11px] text-muted-foreground"
		>
			<AlertCircle aria-hidden="true" className="mt-0.5 size-3.5 shrink-0" />
			<span className="min-w-0 flex-1">
				{t("search.message.unsearched.prefix", {
					items: notices.map(noticeLabel).join(", "),
				})}
			</span>
		</div>
	);
}
