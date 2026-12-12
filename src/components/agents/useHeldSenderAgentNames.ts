import { useShallow } from "zustand/react/shallow";
import { agentIndexOf } from "@/components/agents/useAgentIndex";
import { agentDisplayName } from "@/lib/agents/agentDisplayName";
import type { HmuxHeldPromptSender } from "@/lib/ipc/hmuxContracts";
import { useStore } from "@/store";

/** This app's own names for the Agents that sent held messages, looked up by
 * the Agent id the Backend recorded; an Agent this app does not have has no
 * name here. Re-renders only when one of those names changes. */
export function useHeldSenderAgentNames(
	senders: readonly HmuxHeldPromptSender[] | undefined,
): (agentId: string) => string | undefined {
	const ids = (senders ?? []).flatMap((sender) =>
		sender.agentId === undefined ? [] : [sender.agentId],
	);
	const names = useStore(
		useShallow((state) => {
			const index = agentIndexOf(state.agents);
			return ids.map((id) => {
				const agent = index.get(id);
				return agent ? agentDisplayName(agent) : undefined;
			});
		}),
	);
	return (agentId) => names[ids.indexOf(agentId)];
}
