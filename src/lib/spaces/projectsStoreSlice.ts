// Projects store slice — registered projects (local and SSH) and the pinned
// ordering. Extracted from store.ts as a composition slice (precedent:
// sessionRuntimeStoreSlice); implementations moved verbatim so update and
// error semantics are unchanged. Destructive removal belongs to resourceLifecycle's durable projection transaction.
import { nanoid } from "nanoid";
import { foldersAbove, pathKey } from "@/lib/files/paths";
import { admitWindowsProject } from "@/lib/spaces/registerBackendProject";
import { t } from "@/lib/i18n";
import { remoteProjectDirectory } from "@/lib/ipc";
import { track } from "@/lib/ipc/telemetry";
import { reorder } from "@/lib/persistence/storeCollections";
import {
	createLocalProject,
	inspectLocalProject,
	projectAtPath,
	repositoryOriginFacts,
	trustAddedServerProject,
	type UntrustedProject,
} from "@/lib/spaces/projectAdd";
import type { Project, SshHostConfig } from "@/types";

interface AddedServerProject {
	readonly project: Project;
	/** Why the server didn't take that the person trusts it, or null. */
	readonly untrusted: UntrustedProject | null;
}

export interface ProjectsStoreSlice {
	sharedProjectQuestion: { path: string; answer: (allow: boolean) => void } | null;
	projects: Project[];
	pinnedProjects: string[];

	/** Add a folder a person chose as a location, and trust it with each
	 * provider, listed already or not. Resolves only after the shared
	 * registration writer commits the project. */
	addLocalProject: (path: string) => Promise<Project>;
	/** The project of a folder the person chose for a new agent. It isn't added
	 * to the list; the agent's start does that. */
	inspectChosenFolder: (path: string) => Promise<Project>;
	/** Register a folder without trusting it. */
	registerLocalProject: (path: string) => Promise<Project>;
	observeProjectRepository: (project: Project, isRepo: boolean) => Promise<void>;
	addRemoteProject: (hostId: string, path: string) => Promise<Project>;
	/** The person added a folder on a server: its project, trusted there as
	 * `addLocalProject` does here. Not for an agent or a Run, which only register. */
	addServerProject: (hostId: string, path: string) => Promise<AddedServerProject>;
	/** The project for a folder an agent or a Run works in: the listed one as it
	 * is, so starting an agent by folder never makes a duplicate, or else
	 * registered. It is never trusted: only adding a location is that choice. */
	ensureProjectForPath: (path: string, hostId?: string) => Promise<Project>;
	toggleProjectPin: (id: string) => void;
	moveProject: (dragId: string, targetId: string) => void;
}

/** addRemoteProject reads the host store's SSH hosts. */
type ProjectsHostState = ProjectsStoreSlice & {
	sshHosts: SshHostConfig[];
};

type SliceSet = (
	updater: (
		state: ProjectsHostState,
	) => ProjectsHostState | Partial<ProjectsHostState>,
) => void;

export function createProjectsStoreSlice(
	set: SliceSet,
	get: () => ProjectsHostState,
	registerProject: (candidate: Project) => Promise<Project>,
	observeProjectRepository: ProjectsStoreSlice["observeProjectRepository"],
): ProjectsStoreSlice {
	// A registration the store already knew is a lookup, not an addition.
	const registerNew = async (
		candidate: Project,
		kind: "local" | "ssh",
	): Promise<Project> => {
		const known = new Set(get().projects.map((project) => project.id));
		const registered = await registerProject(candidate);
		if (!known.has(registered.id)) track("project_added", { kind });
		return registered;
	};
	const ask = (path: string) => new Promise<boolean>((resolve, reject) => {
		if (get().sharedProjectQuestion) {
			reject(new Error(t("ipc.dureBackend.sharedProjectAdvice")));
			return;
		}
		const answer = (allow: boolean) => {
			set(() => ({ sharedProjectQuestion: null }));
			resolve(allow);
		};
		// Git spells a Windows path with slashes; only Windows asks.
		set(() => ({ sharedProjectQuestion: { path: path.replace(/\//g, "\\"), answer } }));
	});
	// The question names the repository the chosen folder lies in. A `.git` file
	// that points elsewhere gets no question about that other folder.
	const admitChosen = (path: string, found: Project) => {
		const project = pathKey(found.path);
		const chosen = [path, ...foldersAbove(path)].some((folder) => pathKey(folder) === project);
		return admitWindowsProject(found, chosen ? ask : undefined);
	};
	return {
		sharedProjectQuestion: null,
		projects: [],
		pinnedProjects: [],
		observeProjectRepository,

		addLocalProject: async (path) => {
			const project = await createLocalProject(path, (found) => admitChosen(path, found));
			return registerNew(project, "local");
		},

		inspectChosenFolder: async (path) => {
			const project = await inspectLocalProject(path);
			await admitChosen(path, project);
			return project;
		},

		registerLocalProject: async (path) => {
			const project = await inspectLocalProject(path);
			await admitWindowsProject(project);
			return registerNew(project, "local");
		},

		addRemoteProject: async (hostId, path) => {
			const host = get().sshHosts.find((h) => h.id === hostId);
			if (!host) throw new Error(t("common.sshHostNotFound"));
			const directory = await remoteProjectDirectory(host, path);
			const { name, repositoryKey } = repositoryOriginFacts(
				directory.path,
				directory.origin,
			);
			const p: Project = {
				id: `proj-${nanoid(8)}`,
				name,
				path: directory.path,
				kind: "ssh",
				sshHostId: hostId,
				isRepo: directory.isRepo,
				...(repositoryKey ? { repositoryKey } : {}),
			};
			return registerNew(p, "ssh");
		},

		ensureProjectForPath: async (path, hostId) =>
			projectAtPath(get().projects, path, hostId) ??
			(hostId
				? get().addRemoteProject(hostId, path)
				: get().registerLocalProject(path)),

		addServerProject: async (hostId, path) => {
			const project = await get().ensureProjectForPath(path, hostId);
			return { project, untrusted: await trustAddedServerProject(project, get().sshHosts) };
		},

		toggleProjectPin: (id) =>
			set((s) => ({
				pinnedProjects: s.pinnedProjects.includes(id)
					? s.pinnedProjects.filter((x) => x !== id)
					: [...s.pinnedProjects, id],
			})),
		moveProject: (dragId, targetId) =>
			set((s) => ({ projects: reorder(s.projects, dragId, targetId) })),
	};
}
