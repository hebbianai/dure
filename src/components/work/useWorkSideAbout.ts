import { useAgentServerName } from "@/components/agents/useAgentRowFacts";
import { agentManagerBackendProfileId } from "@/lib/agents/agentChangeWatch";
import { t } from "@/lib/i18n";
import { LOCAL_BACKEND_PROFILE } from "@/lib/ipc/dureProtocolIdentity";
import { useStore } from "@/store";
import type { Agent } from "@/types";

/** This computer, or the server the agent runs on by its name. */
export function useWorkSideRunsOn(agent: Agent): string {
	const server = useAgentServerName(agent.id);
	const onServer = useStore((state) => {
		const backend = agentManagerBackendProfileId(agent);
		return (
			state.projects.find((project) => project.id === agent.projectId)
				?.sshHostId !== undefined ||
			(backend !== undefined && backend !== LOCAL_BACKEND_PROFILE)
		);
	});
	return onServer && server ? server : t("common.backend.thisComputer");
}
