// The bar of a stopped agent, with the press that tells it to go on (#4550).
import type { ReactNode } from "react";
import { ChatTurnFailureSurfaceProvider } from "@/components/agents/chat/ChatTurnFailureActions";
import { type GoOn, useGoOn } from "@/components/agents/chat/useGoOn";
import { useNativeAgentResponseState } from "@/components/agents/useAgentDisplayState";
import type { Agent } from "@/types";

/** That press for a terminal agent, while its Host reports the error it
 * stands at. */
export function useTerminalGoOn(agent: Agent): GoOn | undefined {
	const { runtime } = useNativeAgentResponseState(agent);
	const stop =
		runtime?.lifecycle === "running" && runtime.attention === "error"
			? JSON.stringify([runtime.terminalEpoch, runtime.attentionId ?? runtime.attentionSinceUnixMs])
			: undefined;
	return useGoOn(agent, stop);
}

/** Gives the bar in `children` that press. */
export function WorkStoppedAgent({ agent, children }: { agent: Agent; children: ReactNode }) {
	return <ChatTurnFailureSurfaceProvider goOn={useTerminalGoOn(agent)}>{children}</ChatTurnFailureSurfaceProvider>;
}
