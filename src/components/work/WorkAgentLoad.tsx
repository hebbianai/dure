import {
	AgentLoadLine,
	NativeAgentLoad,
	useAgentLoad,
} from "@/components/agents/chat/AgentLoadLine";
import { WorkDigest } from "@/components/work/WorkDigest";
import { useNativeAgentResponseState } from "@/components/agents/useAgentDisplayState";
import { sendAgentChatMessage } from "@/lib/agents/chat/agentChatSessionRuntime";
import { agentSessionWindowTarget } from "@/lib/workspace/window/agentSessionWindowTarget";
import type { Agent } from "@/types";

/** A direct message would become team text. Use the agent's prompt, as
 * its own conversation does, acquiring a Chat session only on confirmation. */
export function WorkAgentLoad({
	agent,
	profile,
}: {
	agent: Agent;
	profile: string;
}) {
	const target = agentSessionWindowTarget(agent);
	const { runtime, state } = useNativeAgentResponseState(agent);
	if (target?.kind === "chat")
		return (
			<AgentLoadLine
				indented
				agentId={agent.id}
				profile={profile}
				provider={agent.provider}
				busy={state === "working"}
				disabled={state === "exited"}
				send={(text) =>
					sendAgentChatMessage({
						agentId: agent.id,
						profile: target.profile,
						text,
						afterTurn: true,
					})
				}
			/>
		);
	if (!target || !runtime) return <RestingDigest agentId={agent.id} profile={profile} />;
	return (
		<NativeAgentLoad
			indented
			agent={agent}
			runtime={runtime}
			profile={profile}
		/>
	);
}

/** A resting agent still has an inbox even without a live terminal. */
function RestingDigest(target: { agentId: string; profile: string }) {
	const { fact } = useAgentLoad(target);
	return fact?.digest ? <WorkDigest {...fact.digest} indented /> : null;
}
