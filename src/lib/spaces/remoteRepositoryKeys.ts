// Keeps the repository key of server projects as their origin is now, as
// localProjectReconciliation does at every start for this computer's. It
// never goes looking for a server: each project is read once per app session,
// after the server's backend check, or git there as one of the app's views
// opened, found that it answers.
import { remoteProjectDirectory } from "@/lib/ipc";
import { sshHostOfProfile } from "@/lib/ipc/dureBackendProfiles";
import { useBackendCompatibilityStore } from "@/lib/platform/backendCompatibilityStore";
import {
	repositoryOriginFacts,
	withRepositoryKey,
} from "@/lib/spaces/projectAdd";
import { useStore } from "@/store";
import type { Project } from "@/types";

/** The Hosts whose backend's last check reported its release, and the ones
 * git answered on. */
function answeringHosts(
	gitAnswered: ReadonlySet<string>,
): ReadonlySet<string | undefined> {
	const { sshHosts } = useStore.getState();
	const { backends, profiles } = useBackendCompatibilityStore.getState();
	// Any other status can come from this computer's own records.
	const heard = backends.flatMap((backend) =>
		"version" in backend && backend.version
			? profiles.filter(({ id }) => id === backend.profileId)
			: [],
	);
	return new Set([
		...heard.map((it) => sshHostOfProfile(it, profiles, sshHosts)?.id),
		...gitAnswered,
	]);
}

/** What the running watch does when git answers on a server. */
let gitAnsweredOn: ((hostId: string) => void) | undefined;

/** Git answered on SSH Host `hostId` as a view opened, such as an agent's
 * pane: the server answers, also where no Dure backend runs to report it. */
export function serverGitAnswered(hostId: string): void {
	gitAnsweredOn?.(hostId);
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
	const gitAnswered = new Set<string>();
	let reads = Promise.resolve();
	const follow = () => {
		const unread = useStore
			.getState()
			.projects.filter(
				({ id, sshHostId, isRepo }) => sshHostId && isRepo && !asked.has(id),
			);
		if (unread.length === 0) return;
		const answering = answeringHosts(gitAnswered);
		for (const project of unread) {
			if (!answering.has(project.sshHostId)) continue;
			asked.add(project.id);
			// One at a time; one that fails leaves its project as it was.
			reads = reads.then(() => readKey(project)).catch(() => undefined);
		}
	};
	const onGitAnswered = (hostId: string) => {
		if (gitAnswered.has(hostId)) return;
		gitAnswered.add(hostId);
		follow();
	};
	gitAnsweredOn = onGitAnswered;
	follow();
	const stops = [
		useStore.subscribe((state, previous) => {
			if (state.projects !== previous.projects) follow();
		}),
		useBackendCompatibilityStore.subscribe(follow),
	];
	return () => {
		if (gitAnsweredOn === onGitAnswered) gitAnsweredOn = undefined;
		for (const stop of stops) stop();
	};
}
