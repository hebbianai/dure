import type { LaunchRuntime } from "@/lib/agents/providerModelRequirements";
import { supportsStructuredChat } from "@/lib/agents/providers";
import { agentSpawnInteractionPreference } from "@/lib/workspace/pane/interfaceMode";
import type { Provider } from "@/types";

/** Where a new agent runs: in Chat when its provider has one, unless the
 * Default agent pane setting pins new agents to a Terminal. */
export function agentSpawnRuntime(
	provider: Provider,
	prefs?: { defaultAgentPane?: unknown },
): LaunchRuntime {
	return supportsStructuredChat(provider) &&
		!agentSpawnInteractionPreference(prefs)
		? "chat"
		: "terminal";
}
