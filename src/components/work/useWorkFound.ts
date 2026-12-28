import { useMemo, useSyncExternalStore } from "react";
import { useShallow } from "zustand/react/shallow";
import type { WorkListAgent, WorkRow } from "@/components/work/useWorkConversations";
import { directConversations } from "@/lib/team/direct/appDirectConversations";
import type { DirectConversation } from "@/lib/team/direct/directConversations";
import { agentTitle } from "@/lib/agents/agentTitle";
import {
	conversationPresentationRevision,
	subscribeConversationPresentation,
} from "@/lib/agents/chat/conversationPresentationState";
import {
	type RowAgentWords,
	type WorkConversationList,
	findWorkConversations,
} from "@/lib/work/conversationList";
import { useWorkConversationStore } from "@/lib/work/workConversationStore";
import { useStore } from "@/store";

const NO_NAMES: readonly string[] = [];

/** What search found in the Work list (#2651): every agent and conversation
 * that holds what the person typed, the managed and ended ones too. What was
 * said is found beside them (`WorkMessageMatches`).
 * Undefined while there is nothing to search for. */
export function useWorkFound(
	list: Pick<WorkConversationList<WorkListAgent, DirectConversation>, "every">,
): readonly WorkRow[] | undefined {
	const query = useWorkConversationStore((state) => state.query) ?? "";
	const searching = query.trim() !== "";
	const every = list.every;
	// A provider-reported title re-renders the reader, as useAgentTitle.
	useSyncExternalStore(
		subscribeConversationPresentation,
		conversationPresentationRevision,
		conversationPresentationRevision,
	);
	const names = useStore(
		useShallow((state) =>
			searching ? every.map((row) => (row.agent ? agentTitle(row.agent.app, state) : "")) : NO_NAMES,
		),
	);
	const projects = useStore((state) => state.projects);
	return useMemo(() => {
		if (!searching) return undefined;
		const words = new Map<string, RowAgentWords>(
			every.map((row, index) => [
				row.key,
				{
					name: names[index],
					agent: row.agent?.app,
					project: projects.find((each) => each.id === row.agent?.app.projectId)?.name,
					messagesSearched: row.direct !== undefined && directConversations().searches(row.direct.source.profile),
				},
			]),
		);
		return findWorkConversations(every, query, (row) => words.get(row.key) ?? {});
	}, [searching, every, names, projects, query]);
}
