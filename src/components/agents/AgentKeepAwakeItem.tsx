import { Coffee, Moon } from "lucide-react";
import { type ComponentType, type ReactNode, useEffect, useState } from "react";
import { useAgentRecoveryBackendProfileId } from "@/components/agents/useRecoveryPin";
import { agentDisplayName } from "@/lib/agents/agentDisplayName";
import { t } from "@/lib/i18n";
import { type AgentKeepAwake, createAgentKeepAwakeClient } from "@/lib/ipc/dureAgentKeepAwake";
import { showErrorToast } from "@/lib/toast";
import type { Agent } from "@/types";

/** An agent menu's "Keep awake", and "Allow to rest" while that is set
 * (#3928). The agent's backend is asked each time the menu opens, since the
 * CLI changes it too; without an answer, as from a backend that predates it,
 * the entry isn't there. Mount it in the menu's content, which Radix mounts
 * only while the menu is open. */
export function AgentKeepAwakeItem({
	agent,
	Item,
}: {
	agent: Agent;
	Item: ComponentType<{ disabled?: boolean; onSelect: () => void; children: ReactNode }>;
}) {
	const profileId = useAgentRecoveryBackendProfileId(agent.id);
	const [read, setRead] = useState<AgentKeepAwake | "reading" | "none">("reading");
	useEffect(() => {
		if (!profileId) return;
		let current = true;
		createAgentKeepAwakeClient(profileId)
			.get(agent.id)
			.then(
				(answer) => current && setRead(answer),
				() => current && setRead("none"),
			);
		return () => {
			current = false;
		};
	}, [agent.id, profileId]);
	if (!profileId || read === "none") return null;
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
