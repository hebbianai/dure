import { Titled } from "@/components/ui/tooltip";
import { UsageRing } from "@/components/ui/usage-ring";
import type { AgentLaunchSelectionPresentationV1 } from "@/lib/agents/agentLaunchSelectionSurface";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import {
	contextCatalog,
	contextUsage,
	contextUsageKey,
	type ContextCatalog,
	type ContextUsage,
} from "@/lib/agents/chat/contextUsage";
import { t } from "@/lib/i18n";
import { useKeptObservation } from "./useObservedTurnSettings";

export function ChatContextUsage({
	session,
	selection,
}: {
	session: AgentChatSessionView;
	selection?: AgentLaunchSelectionPresentationV1;
}) {
	const key = contextUsageKey(session);
	const history = [
		session.page?.rows,
		session.page?.finalCursor.sequence,
		session.continuousFrom,
	];
	const catalog = useKeptObservation<ContextCatalog>(key, history, (previous) =>
		contextCatalog(session, previous),
	);
	const usage = useKeptObservation<ContextUsage>(
		key,
		[...history, catalog, selection?.model, selection?.nextTurn?.modelWaiting],
		(previous) => contextUsage(session, selection, previous, catalog),
	);
	if (!usage) return null;
	const label = t("agents.chat.contextUsed", { percent: usage.percent });
	const detail = t("agents.chat.contextTokens", {
		used: usage.used,
		capacity: usage.capacity,
	});
	return (
		<Titled
			key={session.draftIdentity.interactionSessionId}
			title={
				<>
					{label}
					<span className="block text-meta opacity-80">{detail}</span>
				</>
			}
		>
			<span
				role="img"
				data-slot="chat-context"
				aria-label={`${label}. ${detail}`}
				className="relative mr-1 size-4 shrink-0"
			>
				<UsageRing
					pct={usage.percent}
					level={usage.warning ? "warning" : "normal"}
					// Beside Send, an arc that moves would read as work in progress.
					arcClassName={usage.warning ? "" : "dark:stroke-foreground/85"}
				/>
			</span>
		</Titled>
	);
}
