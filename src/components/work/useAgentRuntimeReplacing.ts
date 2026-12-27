import {
	agentLaunchKey,
	useAgentLaunchHolds,
} from "@/lib/agents/agentLaunchHolds";
import { useChatHandoverInFlight } from "@/lib/agents/chatHandoverRuntime";
import { useManagedCredentialSwitchTransition } from "@/lib/sessions/managed/managedCredentialSwitchTransition";
import type { Agent } from "@/types";

/** Whether something in this window replaces the Agent's runtime now: Work's
 * box and its About take no pick of launch settings meanwhile (#4171). */
export function useAgentRuntimeReplacing(agent: Agent): boolean {
	const switching = useManagedCredentialSwitchTransition(agent.id);
	const handingOver = useChatHandoverInFlight(agent.id);
	const key = agentLaunchKey(agent);
	const held = useAgentLaunchHolds((holds) => key in holds);
	return switching || handingOver || held;
}
