import { useQuickDispatchNoticeContext } from "@/components/agents/quickDispatch/useQuickDispatch";
import { WholeWords } from "@/components/ui/whole-words";
import type { QuickDispatchStart } from "@/lib/agents/quickDispatch/quickDispatchNotice";
import { t } from "@/lib/i18n";

/** The agents that New agent is starting, at the top of the agent list: a line
 *  for each until it has its row. Where a start can take minutes, it says what
 *  takes them. */
export function WorkStarts({ starts }: { starts: readonly QuickDispatchStart[] }) {
	const { hostName } = useQuickDispatchNoticeContext();
	return starts.map(({ intentId, host: target, mayDownloadClaude }) => {
		const host = hostName(target);
		const says = [
			host === null ? t("work.list.starting") : t("work.list.startingOn", { host }),
			...(mayDownloadClaude
				? [
						t(
							host === null
								? "agents.quickDispatch.progress.firstClaudeChat"
								: "agents.quickDispatch.progress.firstClaudeChatThere",
						),
					]
				: []),
		];
		return (
			<p key={intentId} className="shrink-0 px-3 py-2 text-meta text-muted-foreground">
				<WholeWords text={says.join(" ")} />
			</p>
		);
	});
}
