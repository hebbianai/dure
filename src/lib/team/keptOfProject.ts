import { resolveBackendAgentTarget } from "@/lib/agents/agentBackendProfile";
import { sameSshAddress, type SshAddress } from "@/lib/ssh/sshAddress";
import { executeProjectRemoval, type ProjectRemovalPlan } from "@/lib/agents/resourceLifecycle";
import { linkedHostId, listDureBackendProfilesIfAny } from "@/lib/ipc/dureBackendProfiles";
import { forgetKeptOfProject, forgetKeptOfServer } from "@/lib/ipc/keptValues";
import { useStore } from "@/store";
import type { Project, SshHostConfig } from "@/types";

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

/** The row can be edited while a profile linked to it still dials the
 * previous address. Keep each login another row (or project) still uses.
 * An unreadable catalog cannot rule out a shared login. */
async function forgetLogins(removed: SshHostConfig, project?: Project): Promise<boolean> {
	const profiles = await listDureBackendProfilesIfAny().catch(() => undefined);
	if (!profiles || profiles.some(({ hostLinkUnread }) => hostLinkUnread)) return true;
	const { projects, sshHosts } = useStore.getState();
	const logins = (host: SshHostConfig) => [
		host, ...profiles.flatMap((profile) => linkedHostId(profile) === host.id && profile.target.source === "ssh"
			? [profile.target.remote] : []),
	];
	const remaining = sshHosts.filter((item) => item.id !== removed.id);
	const all = [removed, ...remaining];
	const unique = logins(removed).filter((login, index, list) =>
		list.findIndex((other) => sameSshAddress(login, other)) === index);
	const results = await Promise.all(unique.map(async (login) => {
		const uses = (host: SshHostConfig) => logins(host).some((address) => sameSshAddress(login, address));
		if (!project) {
			if (remaining.some(uses)) return false;
			const result = await forgetKeptOfServer(login);
			return !result.taken || result.left > 0;
		}
		const others = projects.filter((item) => item.id !== project.id && item.kind === "ssh"
			&& all.some((host) => host.id === item.sshHostId && uses(host)));
		const result = await forgetKeptOfProject(project.path, others.map(({ path }) => path), login);
		return !result.taken || result.left > 0;
	}));
	return results.some(Boolean);
}

export const forgetKeptOfRemovedServer = (host: SshHostConfig) => forgetLogins(host);

/** Whether any passwords or keys may be left for a removed project. */
export async function forgetKeptOfRemovedProject(removed: Project, server?: SshHostConfig): Promise<boolean> {
	if (removed.kind === "ssh") return server ? forgetLogins(server, removed) : true;
	const stay = useStore.getState().projects.filter(({ id, kind }) => id !== removed.id && kind === removed.kind);
	const forgotten = await forgetKeptOfProject(removed.path, stay.map(({ path }) => path));
	return !forgotten.taken || forgotten.left > 0;
}

/** Removes the project as planned, then what is kept for it, and says whether
 * any of that may be left. It throws only when the project stays. */
export async function removeProjectAndKept(plan: ProjectRemovalPlan): Promise<{ keptLeft: boolean; server?: string }> {
	await executeProjectRemoval(plan);
	const project = plan.project;
	const server = project?.kind === "ssh" ? plan.sshHostScope.find((item) => item.hostId === project.sshHostId)?.host : undefined;
	return { server: server?.name || server?.host, keptLeft: project !== undefined && (await forgetKeptOfRemovedProject(project, server)) };
}
