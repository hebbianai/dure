import { Webhook } from "lucide-react";
import { ChatSystemRow } from "@/components/agents/chat/ChatSystemRow";
import type { SkippedHooks } from "@/lib/agents/chat/skippedHooks";
import { t } from "@/lib/i18n";

/** Says which hooks the provider doesn't run in this Chat, and where the
 * person can review them. A hook may come from a repository somebody just
 * cloned, so the row reports and doesn't ask for an approval. Behind the line
 * is what each hook runs on, where it comes from and why it is left out. */
export function ChatSkippedHooks({
	skipped: { count, hooks },
	rowKey,
}: {
	skipped: SkippedHooks;
	rowKey: string;
}) {
	const unnamed = count - hooks.length;
	return (
		<ChatSystemRow
			data-skipped-hooks
			icon={Webhook}
			wraps
			disclosureKey={`skipped-hooks:${rowKey}`}
			line={
				<span className="min-w-0">
					{t(
						count === 1
							? "agents.chat.skippedHooks.one"
							: "agents.chat.skippedHooks.other",
						{ count },
					)}
				</span>
			}
		>
			{hooks.length > 0 && (
				<ul
					data-selectable
					className="mt-1 border-l border-glass-hairline pl-3"
				>
					{hooks.map((hook, index) => (
						// The provider's own order; two of them can read the same.
						<li key={index}>
							{t("agents.chat.skippedHooks.hook", {
								event: hook.event,
								source: t(`agents.chat.skippedHooks.source.${hook.source}`),
								reason: t(`agents.chat.skippedHooks.reason.${hook.reason}`),
							})}
						</li>
					))}
					{unnamed > 0 && (
						<li>{t("agents.chat.skippedHooks.more", { count: unnamed })}</li>
					)}
				</ul>
			)}
		</ChatSystemRow>
	);
}
