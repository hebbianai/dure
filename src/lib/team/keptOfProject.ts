import { resolveBackendAgentTarget } from "@/lib/agents/agentBackendProfile";
import { sameSshAddress, type SshAddress } from "@/lib/ssh/sshAddress";
import { executeProjectRemoval, type ProjectRemovalPlan } from "@/lib/agents/resourceLifecycle";
import { forgetKeptOfProject } from "@/lib/ipc/keptValues";
import { useStore } from "@/store";
import type { Project } from "@/types";

/** Use the saved name for a login. It may be gone after server removal. */
export function useServerName() {
	const hosts = useStore((state) => state.sshHosts);
	return (address: SshAddress) => hosts.find((host) => sameSshAddress(host, address))?.name || address.host;
}

/** The app's record of the agent, independent of what the command or
 * server claims. Read again on submit, including in a detached window. */
export function serverProjectFor(profile: string, agentId: string, { projects, agents } = useStore.getState()) {
	const target = resolveBackendAgentTarget(agents, projects, agentId, profile);
	if (target.kind !== "match") return;
	return projects.find((project) => project.id === target.agent.projectId && project.kind === "ssh")?.path;
}

export function useServerProject(profile: string, agentId?: string) {
	return useStore((state) => agentId ? serverProjectFor(profile, agentId, state) : undefined);
}

/** Forgets the passwords and keys kept for `removed` (#4625), unless another
 * project on the same computer shares them, and says whether any may be left. The project is
 * gone from Dure by then, so that is no failed removal: Settings lists them. */
export async function forgetKeptOfRemovedProject(removed: Project, server?: SshAddress): Promise<boolean> {
	const { projects, sshHosts } = useStore.getState();
	if (removed.kind === "ssh" && !server) return true;
	const stay = projects.filter(({ id, kind, sshHostId }) => {
		if (id === removed.id || kind !== removed.kind) return false;
		if (!server) return true;
		const host = sshHosts.find((item) => item.id === sshHostId);
		return host && sameSshAddress(host, server);
	});
	const forgotten = await forgetKeptOfProject(removed.path, stay.map(({ path }) => path), server);
	return !forgotten.taken || forgotten.left > 0;
}

/** Removes the project as planned, then what is kept for it, and says whether
 * any of that may be left. It throws only when the project stays. */
export async function removeProjectAndKept(plan: ProjectRemovalPlan): Promise<{ keptLeft: boolean }> {
	await executeProjectRemoval(plan);
	const project = plan.project;
	const server = project?.kind === "ssh" ? plan.sshHostScope.find((item) => item.hostId === project.sshHostId)?.host : undefined;
	return { keptLeft: project !== undefined && (await forgetKeptOfRemovedProject(project, server)) };
}
