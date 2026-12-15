import { resolveSelectedDureBackendRouteAuthority } from "@/lib/ipc/dureBackend";
import { resolveSshHostDureBackendRouteAuthority } from "@/lib/ipc/dureBackendProfiles";
import type { DureBackendRouteAuthorityV1 } from "@/lib/ipc/dureBackendRoute";
import { useStore } from "@/store";
import type { Project, SshHostConfig } from "@/types";

type ProjectLocation = Pick<Project, "kind" | "sshHostId">;

/** The registered SSH Host a project's files are on; undefined for a project
 * on this computer. */
export function projectSshHost(
	project: ProjectLocation,
): SshHostConfig | undefined {
	return project.kind === "ssh"
		? useStore.getState().sshHosts.find((host) => host.id === project.sshHostId)
		: undefined;
}

/** The backend that runs a project's agents: this computer's for a local
 * project, the Host's for an SSH project. Undefined when the Host has none, so
 * the app runs its agents over the Host's Hmux itself. A Host whose backend
 * can't be used rejects instead: its agents never start outside it. */
export async function resolveProjectBackend(
	project: ProjectLocation,
): Promise<DureBackendRouteAuthorityV1 | undefined> {
	if (project.kind === "local") {
		return resolveSelectedDureBackendRouteAuthority("local");
	}
	return project.sshHostId === undefined
		? undefined
		: resolveSshHostDureBackendRouteAuthority(
				project.sshHostId,
				useStore.getState().sshHosts,
			);
}
