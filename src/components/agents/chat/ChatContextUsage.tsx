import { Titled } from "@/components/ui/tooltip";
import { UsageRing } from "@/components/ui/usage-ring";
import type { AgentLaunchSelectionPresentationV1 } from "@/lib/agents/agentLaunchSelectionSurface";
import type { AgentChatSessionView } from "@/lib/agents/chat/agentChatSessionView";
import {
	contextUsage,
	contextUsageKey,
	type ContextUsage,
} from "@/lib/agents/chat/contextUsage";
import { useKeptObservation } from "./useObservedTurnSettings";
import { t } from "@/lib/i18n";

export function ChatContextUsage({
	session,
	selection,
}: {
	session: AgentChatSessionView;
	selection?: AgentLaunchSelectionPresentationV1;
}) {
	const usage = useKeptObservation<ContextUsage>(
		contextUsageKey(session),
		(previous) => contextUsage(session, selection, previous),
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
				className="relative size-4 shrink-0"
			>
				<UsageRing
					pct={usage.percent}
					level={usage.warning ? "warning" : "normal"}
				/>
			</span>
		</Titled>
	);
}
