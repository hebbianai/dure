// Keeps the repository key of server projects as their origin is now, as
// localProjectReconciliation does at every start for this computer's. It
// never goes looking for a server: each project is read once per app session,
// after another read found that its server answers.
import { remoteProjectDirectory } from "@/lib/ipc";
import { sshHostOfProfile } from "@/lib/ipc/dureBackendProfiles";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import {
	repositoryOriginFacts,
	withRepositoryKey,
} from "@/lib/spaces/projectAdd";
import { projectIndexFor } from "@/lib/spaces/projectIndex";
import { useStore } from "@/store";
import type { Project } from "@/types";

/** The Hosts whose backend's last check reported its release, or where git
 * status was last read for one of their agents. */
function answeringHosts(): ReadonlySet<string | undefined> {
	const { agents, projects, sshHosts, gitStatuses, gitStatusErrors } =
		useStore.getState();
	const { backends, profiles } = useBackendCompatibilityStore.getState();
	// Any other status can come from this computer's own records.
	const heard = backends.flatMap((backend) =>
		"version" in backend && backend.version
			? profiles.filter(({ id }) => id === backend.profileId)
			: [],
	);
	const { byId } = projectIndexFor(projects);
	return new Set([
		...heard.map((it) => sshHostOfProfile(it, profiles, sshHosts)?.id),
		...agents
			.filter(({ id }) => id in gitStatuses && !(id in gitStatusErrors))
			.map(({ projectId }) => byId.get(projectId)?.sshHostId),
	]);
}

async function readKey(read: Project): Promise<void> {
	const { sshHosts } = useStore.getState();
	const host = sshHosts.find(({ id }) => id === read.sshHostId);
	if (!host) return;
	const { isRepo, origin } = await remoteProjectDirectory(host, read.path);
	if (!isRepo) return;
	const { repositoryKey } = repositoryOriginFacts(read.path, origin);
	useStore.setState(({ projects }) => ({
		projects: projects.map((project) =>
			project.id === read.id && project.path === read.path
				? withRepositoryKey(project, repositoryKey)
				: project,
		),
	}));
}

/** Returns the stop. */
export function installRemoteRepositoryKeys(): () => void {
	const asked = new Set<string>();
	let reads = Promise.resolve();
	const follow = () => {
		const unread = useStore
			.getState()
			.projects.filter(
				({ id, sshHostId, isRepo }) => sshHostId && isRepo && !asked.has(id),
			);
		if (unread.length === 0) return;
		const answering = answeringHosts();
		for (const project of unread) {
			if (!answering.has(project.sshHostId)) continue;
			asked.add(project.id);
			// One at a time; one that fails leaves its project as it was.
			reads = reads.then(() => readKey(project)).catch(() => undefined);
		}
	};
	follow();
	const stops = [
		useStore.subscribe((state, previous) => {
			if (
				state.projects !== previous.projects ||
				state.gitStatuses !== previous.gitStatuses
			) {
				follow();
			}
		}),
		useBackendCompatibilityStore.subscribe(follow),
	];
	return () => {
		for (const stop of stops) stop();
	};
}
