// The projects on servers from before Dure recorded there that the person
// trusts them (#4448). They are asked about once, all of a server's in one
// question. A project added since is trusted as it is added, so none registered
// later, by an agent for one, is ever among them.
import { hostBackend } from "@/lib/ipc/dureBackendProfiles";
import { MAX_SERVER_PROJECTS, readServerProjectTrust } from "@/lib/ipc/dureFolderQuestions";
import { clientStorage } from "@/lib/persistence/clientStorage";
import type { Project, SshHostConfig } from "@/types";

type Profiles = Parameters<typeof hostBackend>[1];

/** What trusting one folder there means: a project, with those that are
 * worktrees of it. */
export interface EarlierProject {
	/** The folder the server would trust: a worktree's repository. */
	readonly folder: string;
	readonly name: string;
	/** The projects' own folders. */
	readonly paths: readonly string[];
	readonly ids: readonly string[];
}

/** The one question about the projects on a server. */
export interface EarlierProjects {
	/** The server's backend profile. */
	readonly server: string;
	readonly projects: readonly EarlierProject[];
}

/** The IDs of the projects still to ask about, from when this app first had the
 * question. */
const KEY = "dure-projects-from-before-server-trust-v1";

/** Null: never recorded. What can't be read was recorded once, and nothing is
 * left to ask of it: recorded anew, it would name projects registered since. */
function toAsk(): readonly string[] | null {
	try {
		const entry = clientStorage.getItem(KEY);
		if (entry === null) return null;
		const stored: unknown = JSON.parse(entry);
		return Array.isArray(stored) ? stored.filter((id) => typeof id === "string") : [];
	} catch {
		return [];
	}
}

function record(ids: readonly string[]): void {
	try {
		clientStorage.setItem(KEY, JSON.stringify(ids));
	} catch (error) {
		console.error("[earlier projects]", error);
	}
}

/** The projects on servers the app has now are those from before, the first time. */
export function recordEarlierProjects(projects: readonly Project[]): void {
	if (toAsk() === null)
		record(projects.flatMap(({ id, sshHostId }) => (sshHostId === undefined ? [] : [id])));
}

/** These are asked about no more. One the person left out is asked about by the
 * start that needs it. */
export function settleEarlierProjects(ids: readonly string[]): void {
	const left = toAsk();
	if (left?.some((id) => ids.includes(id))) record(left.filter((id) => !ids.includes(id)));
}

/** What is left to ask about `server`, by the folder a provider there would ask
 * about, or null. */
export async function readEarlierProjects(
	server: string,
	{ projects, sshHosts }: { projects: readonly Project[]; sshHosts: readonly SshHostConfig[] },
	profiles: Profiles,
): Promise<EarlierProjects | null> {
	const left = toAsk() ?? [];
	const there = projects
		.filter(({ id, sshHostId }) => {
			if (sshHostId === undefined || !left.includes(id)) return false;
			const backend = hostBackend(sshHostId, profiles, sshHosts);
			return backend.kind === "one" && backend.profileId === server;
		})
		.slice(0, MAX_SERVER_PROJECTS);
	if (there.length === 0) return null;
	const { asked, trusted } = await readServerProjectTrust(
		server,
		there.map(({ path }) => path),
	);
	settleEarlierProjects(there.filter(({ path }) => trusted.includes(path)).map(({ id }) => id));
	// The person may have answered meanwhile.
	const still = toAsk() ?? [];
	const byFolder = new Map<string, Project[]>();
	for (const project of there) {
		const folder = asked.get(project.path);
		if (folder === undefined || !still.includes(project.id)) continue;
		byFolder.set(folder, [...(byFolder.get(folder) ?? []), project]);
	}
	if (byFolder.size === 0) return null;
	return {
		server,
		projects: [...byFolder].map(([folder, same]) => ({
			folder,
			name: (same.find(({ path }) => path === folder) ?? same[0]).name,
			paths: same.map(({ path }) => path),
			ids: same.map(({ id }) => id),
		})),
	};
}

/** Whether trusting `projects` on `server` still means the folders they were
 * shown with. The card can stand for days, and the server judges what a path
 * means only when the answer arrives. */
export async function stillAsShown(
	server: string,
	projects: readonly EarlierProject[],
): Promise<boolean> {
	const { asked, trusted } = await readServerProjectTrust(
		server,
		projects.flatMap(({ paths }) => paths),
	);
	// Of one trusted meanwhile, nothing is left to trust.
	return projects.every(({ folder, paths }) =>
		paths.every((path) => asked.get(path) === folder || trusted.includes(path)),
	);
}
