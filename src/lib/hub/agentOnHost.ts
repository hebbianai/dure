import { agentManagerBackendProfileId } from "@/lib/agents/agentChangeWatch";
import { agentSshHostId } from "@/lib/agents/agentHostReferences";
import type { AlertingHost } from "@/lib/ipc/notifications";
import type { Agent, Project } from "@/types";

/**
 * The Host an agent's alerts may reach the phones from by themselves (#2247):
 * the one it runs on through that Host's own backend, whose phone hub alerts
 * for it too. Undefined on this computer, and for an agent on a server that no
 * backend there runs: no hub but this computer's knows of it.
 * `hostIdByProfile` names the Host of a Chat agent whose project this app
 * doesn't have (`agentSshHostId`).
 */
export function agentOnHost(
	agent: Agent,
	projects: readonly Project[],
	hostIdByProfile: ReadonlyMap<string, string>,
): AlertingHost | undefined {
	const boxId = agentSshHostId(agent, projects, hostIdByProfile);
	const profileId = agentManagerBackendProfileId(agent);
	return boxId && profileId ? { boxId, profileId } : undefined;
}
