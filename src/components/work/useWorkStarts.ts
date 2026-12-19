// Store wiring for the starts at the top of the agent list.
import { useQuickDispatchNoticeContext } from "@/components/agents/quickDispatch/useQuickDispatch";
import { type QuickDispatchStart, quickDispatchStarts } from "@/lib/agents/quickDispatch/quickDispatchNotice";
import { useQuickDispatchIntents } from "@/lib/agents/quickDispatch/useQuickDispatchIntents";
import { useStore } from "@/store";

/** The starts under way whose agent has no row of its own yet. */
export function useWorkStarts(): QuickDispatchStart[] {
	const { intents, nowMs } = useQuickDispatchIntents();
	const { claudeChat } = useQuickDispatchNoticeContext();
	const agents = useStore((s) => s.agents);
	const listed = new Set(
		intents
			.filter(({ projectId, resolvedName }) =>
				agents.some((agent) => agent.projectId === projectId && agent.name === resolvedName),
			)
			.map(({ intentId }) => intentId),
	);
	return quickDispatchStarts(intents, { nowMs, claudeChat }).filter(({ intentId }) => !listed.has(intentId));
}
