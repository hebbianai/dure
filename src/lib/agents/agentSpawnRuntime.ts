import type { LaunchRuntime } from "@/lib/agents/providerModelRequirements";
import { supportsStructuredChat } from "@/lib/agents/providers";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { agentSpawnInteractionPreference } from "@/lib/agents/agentSpawnInteractionPreference";
import type { Agent, Provider } from "@/types";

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

const FIRST_LOCAL_CHAT_DOWNLOAD_COPY: Partial<Record<Provider, string>> = {
	claude: "agents.quickDispatch.progress.firstClaudeChat",
};

/** Translation key warning that the first local Chat launch for `provider`
 * downloads its runtime, when `provider` launches in Chat under `prefs` and
 * no local Chat agent for it exists yet. */
export function firstLocalChatDownloadNoticeKey(
	provider: Provider,
	prefs: { defaultAgentPane?: unknown } | undefined,
	agents: readonly Pick<Agent, "provider" | "interactionProfile">[],
): string | undefined {
	const copy = FIRST_LOCAL_CHAT_DOWNLOAD_COPY[provider];
	if (!copy || agentSpawnRuntime(provider, prefs) !== "chat") return undefined;
	const hasLocalChat = agents.some(
		(agent) =>
			agent.provider === provider &&
			agent.interactionProfile?.kind === "structured_protocol" &&
			agent.interactionProfile.backendProfileId === LOCAL_BACKEND_PROFILE,
	);
	return hasLocalChat ? undefined : copy;
}
