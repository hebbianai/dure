import { Coffee, Moon } from "lucide-react";
import { type AgentMenuChoiceProps, useAgentMenuChoice } from "@/components/agents/useAgentMenuChoice";
import { agentDisplayName } from "@/lib/agents/agentDisplayName";
import { t } from "@/lib/i18n";
import { createAgentKeepAwakeClient } from "@/lib/ipc/dureAgentKeepAwake";
import { showErrorToast } from "@/lib/toast";
import type { Agent } from "@/types";

const readChoice = (profileId: string, agent: Agent) =>
	createAgentKeepAwakeClient(profileId).get(agent.id);

/** An agent menu's "Keep awake", and "Allow to rest" while that is set (#3928). */
export function AgentKeepAwakeItem({ agent, Item }: AgentMenuChoiceProps) {
	const { profileId, read } = useAgentMenuChoice(agent, readChoice);
	if (!profileId || !read) return null;
	const kept = read !== "reading" && read.keepAwake;
	return (
		<Item
			disabled={read === "reading"}
			onSelect={() => {
				if (read === "reading") return;
				createAgentKeepAwakeClient(profileId)
					.set(agent.id, !kept, read.routeAuthority)
					.catch(() => showErrorToast(t("agents.keepAwake.failed", { name: agentDisplayName(agent) })));
			}}
		>
			{kept ? <Moon /> : <Coffee />} {t(kept ? "agents.keepAwake.off" : "agents.keepAwake.on")}
		</Item>
	);
}
