import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import type { Agent } from "@/types";

/** Providers whose native CLI queues mid-turn prompts until turn end by
 * default and accepts a guarded immediate-send shortcut (`Alt+M` on `agy`). */
const PROVIDERS_WITH_FLUSH_QUEUED_INPUT = new Set<string>(["antigravity"]);

export function providerSupportsFlushQueuedInput(provider: string): boolean {
	return PROVIDERS_WITH_FLUSH_QUEUED_INPUT.has(provider);
}

/** Whether Work chat can offer a one-click "Send now" action that flushes
 * provider-queued mid-turn input directly into a working native terminal. */
export function canSendQueuedNow(
	agent: Agent | undefined,
	runtime: HmuxAgentRuntimeState | undefined,
	hasUnansweredMessage: boolean,
): boolean {
	if (!hasUnansweredMessage || !agent || !runtime) return false;
	if (!providerSupportsFlushQueuedInput(agent.provider)) return false;
	if (agent.interactionProfile?.kind === "structured_protocol") return false;
	if (agent.runtimeBinding?.runtime !== "hmux_managed_v1") return false;
	return (
		runtime.lifecycle === "running" &&
		runtime.activity === "working" &&
		runtime.attention === "none" &&
		runtime.programStatus?.state === "working"
	);
}
