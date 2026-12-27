import { hostTurnRuns } from "@/lib/agents/agentStateModel";
import { hostPromptTakesMessage } from "@/lib/agents/hostPromptAdmission";
import { sendNativeAgentPrompt } from "@/lib/ipc/dureAgentNativeInput";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** Unlike Chat's durable queue, a command typed into a terminal may be
 * run immediately. Wait on the existing Host observations, even if Work
 * closes, and never carry this across a terminal replacement. */
export async function compactNative(
	agent: Agent,
	backendProfileId: string,
	runtime: HmuxAgentRuntimeState,
	command: string,
) {
	const expectedTerminalEpoch = runtime.terminalEpoch;
	if (hostTurnRuns(runtime)) {
		await new Promise<void>((resolve, reject) => {
			const check = () => {
				const state = useStore.getState();
				const current = state.sessionAgentRuntimeState[agent.sessionId];
				if (
					!current ||
					current.terminalEpoch !== expectedTerminalEpoch ||
					current.lifecycle !== "running"
				) {
					stop();
					reject(new Error("agent_runtime_native_changed"));
					return;
				}
				if (
					hostTurnRuns(current) ||
					!hostPromptTakesMessage(
						current.attention,
						current.programStatus?.state,
					)
				)
					return;
				stop();
				resolve();
			};
			const stop = useStore.subscribe(check);
			check();
		});
	}
	return sendNativeAgentPrompt(
		{ agentId: agent.id, backendProfileId, expectedTerminalEpoch },
		command,
	);
}
