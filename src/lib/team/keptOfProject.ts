import { resolveBackendAgentTarget } from "@/lib/agents/agentBackendProfile";
import { hostBackend, listDureBackendProfilesIfAny } from "@/lib/ipc/dureBackendProfiles";
import { executeProjectRemoval, type ProjectRemovalPlan } from "@/lib/agents/resourceLifecycle";
import { forgetKeptOfProject } from "@/lib/ipc/keptValues";
import { useStore } from "@/store";
import type { Project } from "@/types";

/** The app's record of the agent, independent of what the command or
 * server claims. Read again on submit, including in a detached window. */
export function serverProjectFor(profile: string, agentId: string, { projects, agents } = useStore.getState()) {
	const target = resolveBackendAgentTarget(agents, projects, agentId, profile);
	if (target.kind !== "match") return;
	return projects.find((project) => project.id === target.agent.projectId && project.kind === "ssh")?.path;
}

/** Forgets the passwords and keys kept for `removed` (#4625), unless another
 * project on the same computer shares them, and says whether any may be left. The project is
 * gone from Dure by then, so that is no failed removal: Settings lists them. */
export async function forgetKeptOfRemovedProject(removed: Project): Promise<boolean> {
	const { projects, sshHosts } = useStore.getState();
	let profile: string | undefined;
	if (removed.kind === "ssh") {
		const profiles = await listDureBackendProfilesIfAny().catch(() => undefined);
		if (!profiles || !removed.sshHostId) return true;
		const backend = hostBackend(removed.sshHostId, profiles, sshHosts);
		if (backend.kind !== "one") return true;
		profile = backend.profileId;
	}
	const stay = projects.filter(({ id, kind, sshHostId }) =>
		id !== removed.id && kind === removed.kind && sshHostId === removed.sshHostId);
	const forgotten = await forgetKeptOfProject(removed.path, stay.map(({ path }) => path), profile);
	return !forgotten.taken || forgotten.left > 0;
}

/** Removes the project as planned, then what is kept for it, and says whether
 * any of that may be left. It throws only when the project stays. */
export async function removeProjectAndKept(plan: ProjectRemovalPlan): Promise<{ keptLeft: boolean }> {
	await executeProjectRemoval(plan);
	return { keptLeft: plan.project !== undefined && (await forgetKeptOfRemovedProject(plan.project)) };
}
