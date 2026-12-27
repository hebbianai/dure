// The projects on a server that the person added before Dure recorded there that
// they trust them (#4448). They are asked about once for each server, all in one
// question. A project added since is trusted as it is added.
import { hostBackend } from "@/lib/ipc/dureBackendProfiles";
import { MAX_SERVER_PROJECTS, readServerProjectTrust } from "@/lib/ipc/dureFolderQuestions";
import type { Project, SshHostConfig } from "@/types";

type Profiles = Parameters<typeof hostBackend>[1];

/** The one question about the projects on a server. */
export interface EarlierProjects {
	/** The server's backend profile. */
	readonly server: string;
	readonly projects: readonly Project[];
}

const KEY = "dure-earlier-projects-answered-v1";

/** The servers whose question the person answered. */
function answeredServers(): readonly string[] {
	try {
		const stored: unknown = JSON.parse(window.localStorage.getItem(KEY) ?? "[]");
		return Array.isArray(stored) ? stored.filter((id) => typeof id === "string") : [];
	} catch {
		return [];
	}
}

/** The person answered for `server`: those they left out are asked about by the
 * start that needs one, not here again. */
export function noteEarlierProjectsAnswered(server: string): void {
	const answered = answeredServers();
	if (answered.includes(server)) return;
	try {
		window.localStorage.setItem(KEY, JSON.stringify([...answered, server]));
	} catch (error) {
		console.error("[earlier projects]", error);
	}
}

/** The projects a provider on `server` would still ask about, or null where
 * there is nothing to ask: also once the person has answered, and from then on
 * where every project was found to be trusted. */
export async function readEarlierProjects(
	server: string,
	{ projects, sshHosts }: { projects: readonly Project[]; sshHosts: readonly SshHostConfig[] },
	profiles: Profiles,
): Promise<EarlierProjects | null> {
	if (answeredServers().includes(server)) return null;
	const there = projects
		.filter(({ sshHostId }) => {
			if (sshHostId === undefined) return false;
			const backend = hostBackend(sshHostId, profiles, sshHosts);
			return backend.kind === "one" && backend.profileId === server;
		})
		.slice(0, MAX_SERVER_PROJECTS);
	if (there.length === 0) return null;
	const { asked, trusted } = await readServerProjectTrust(
		server,
		there.map(({ path }) => path),
	);
	const open = there.filter(({ path }) => asked.includes(path));
	if (open.length > 0) return { server, projects: open };
	if (there.every(({ path }) => trusted.includes(path))) noteEarlierProjectsAnswered(server);
	return null;
}
