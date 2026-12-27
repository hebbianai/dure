import {
	CompactionLine,
	NativeCompaction,
} from "@/components/agents/chat/CompactionLine";
import { useNativeAgentResponseState } from "@/components/agents/useAgentDisplayState";
import { sendAgentChatMessage } from "@/lib/agents/chat/agentChatSessionRuntime";
import { agentSessionWindowTarget } from "@/lib/workspace/window/agentSessionWindowTarget";
import type { Agent } from "@/types";

/** A direct message would become team text. Use the agent's prompt, as
 * its own conversation does, acquiring a Chat session only on confirmation. */
export function WorkCompaction({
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
			<CompactionLine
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
	if (!target || !runtime) return null;
	return <NativeCompaction indented agent={agent} runtime={runtime} profile={profile} />;
}
