/**
 * 로컬 프로젝트 추가의 부수효과를 store 밖으로 뺀 슬라이스
 * (store.ts god-file 다이어트, hebbian-frontend-onzg 배선).
 */

import { nanoid } from "nanoid";
import { pathBasename, pathKey } from "@/lib/files/paths";
import {
	trustProjectFolder,
	gitExecLocal,
	gitStatus,
	inspectLocalDirectory,
} from "@/lib/ipc";
import { resolveSshHostDureBackendRouteAuthority } from "@/lib/ipc/dureBackendProfiles";
import { readServerProjectTrust, trustServerProjects } from "@/lib/ipc/dureFolderQuestions";
import { asRecord } from "@/lib/payloadGuards";
import { goesByOtherApp, unpinnedServer } from "@/lib/settings/serverPhones";
import { repositoryDisplayName } from "@/lib/spaces/repositoryDisplayName";
import { repositoryKeyFromOrigin } from "@/lib/spaces/repositoryKey";
import type { Project, SshHostConfig } from "@/types";

/** What a repository's `origin` says of it. The address itself goes no
 * further: it can hold a password or token. */
export interface RepositoryOriginFacts {
	readonly name: string;
	/** Null when it names no repository on a host; absent when it could not be
	 * read, which says nothing about a key known before. */
	readonly repositoryKey?: string | null;
}

export interface LocalProjectIdentity extends RepositoryOriginFacts {
	readonly path: string;
}

/** The facts of the repository at `path`, from its origin: null for one
 * without, undefined when the read failed. */
export function repositoryOriginFacts(
	path: string,
	origin: string | null | undefined,
): RepositoryOriginFacts {
	return {
		name: repositoryDisplayName(path, origin ?? undefined),
		...(origin === undefined
			? {}
			: { repositoryKey: origin ? (repositoryKeyFromOrigin(origin) ?? null) : null }),
	};
}

/** `project` with the key its origin was read to have, itself when that
 * changes nothing. */
export function withRepositoryKey(
	project: Project,
	repositoryKey: string | null | undefined,
): Project {
	if (
		repositoryKey === undefined ||
		repositoryKey === (project.repositoryKey ?? null)
	) {
		return project;
	}
	const { repositoryKey: _previous, ...rest } = project;
	return repositoryKey === null ? rest : { ...rest, repositoryKey };
}

/** 경로의 마지막 이름을 프로젝트 표시 이름으로. */
export function projectNameForPath(path: string): string {
	return pathBasename(path);
}

export function projectAtPath(
	projects: readonly Project[],
	path: string,
	sshHostId?: string,
): Project | undefined {
	const key = pathKey(path);
	return projects.find(
		(project) =>
			pathKey(project.path) === key &&
			(sshHostId
				? project.kind === "ssh" && project.sshHostId === sshHostId
				: project.kind === "local"),
	);
}

/** Decide identity once against the latest stored list, not a window cache.
 * Preserve chosen names and positive repository observations, and take the
 * repository key the folder was just read to have. */
export function planProjectRegistration(
	projects: Project[],
	candidate: Project,
) {
	const existing = projectAtPath(projects, candidate.path, candidate.sshHostId);
	if (!existing)
		return { projects: [...projects, candidate], project: candidate };
	const becomesRepo =
		existing.kind === "local" && !existing.isRepo && candidate.isRepo;
	const project = withRepositoryKey(
		becomesRepo ? { ...existing, isRepo: true } : existing,
		candidate.repositoryKey,
	);
	if (project === existing) return { projects, project: existing };
	return {
		projects: projects.map((item) =>
			item.id === existing.id ? project : item,
		),
		project,
	};
}

/** Refresh only the inspected registration. A late check must not recreate a
 * removed project, overwrite a rename, or change a newer observation. */
export function applyProjectRepositoryObservation(
	projects: Project[],
	inspected: Project,
	isRepo: boolean,
): Project[] {
	return projects.map((project) =>
		project.id === inspected.id && project.kind === "local" &&
		inspected.kind === "local" && project.path === inspected.path &&
		project.isRepo === inspected.isRepo && project.isRepo !== isRepo
			? { ...project, isRepo }
			: project,
	);
}

/** `git worktree list --porcelain -z`는 primary worktree를 첫 record로 준다. */
function primaryWorktreePath(output: string): string | undefined {
	const firstField = output.split("\0", 1)[0];
	if (!firstField?.startsWith("worktree ")) return undefined;
	return firstField.slice("worktree ".length) || undefined;
}

/** Project는 checkout이 아니라 repository를 나타낸다. linked worktree에서
 * 시작해도 Git이 선언한 primary worktree를 canonical Project 경로로 쓴다. */
async function canonicalLocalProjectPath(path: string): Promise<string> {
	const result = await gitExecLocal(path, [
		"worktree",
		"list",
		"--porcelain",
		"-z",
	]).catch(() => undefined);
	if (result?.code !== 0) return path;
	return primaryWorktreePath(result.stdout) ?? path;
}

/** What `git remote get-url` exits with when there is no such remote. */
const NO_SUCH_REMOTE = 2;

async function localRepositoryOrigin(
	path: string,
): Promise<string | null | undefined> {
	const result = await gitExecLocal(path, [
		"remote",
		"get-url",
		"origin",
	]).catch(() => undefined);
	if (result?.code === 0) return result.stdout;
	return result?.code === NO_SUCH_REMOTE ? null : undefined;
}

/** Canonical checkout, display name and repository key observed from the same
 * repository. */
export async function inspectLocalProjectIdentity(
	path: string,
): Promise<LocalProjectIdentity> {
	const canonicalPath = await canonicalLocalProjectPath(path);
	return {
		path: canonicalPath,
		...repositoryOriginFacts(
			canonicalPath,
			await localRepositoryOrigin(canonicalPath),
		),
	};
}

/** Inspect a local folder without admitting it into persistent project state. */
export async function inspectLocalProject(path: string): Promise<Project> {
	const directory = await inspectLocalDirectory(path);
	const identity = await inspectLocalProjectIdentity(directory);
	// Directory admission is authoritative; Git only enriches the project.
	const status = await gitStatus(identity.path).catch(() => ({ isRepo: false }));
	return {
		id: `proj-${nanoid(8)}`,
		name: status.isRepo ? identity.name : projectNameForPath(identity.path),
		path: identity.path,
		kind: "local",
		isRepo: status.isRepo,
		...(status.isRepo && identity.repositoryKey
			? { repositoryKey: identity.repositoryKey }
			: {}),
	};
}

/**
 * Create a local project for a folder the user explicitly selected. A folder
 * that a Run or a CLI names is registered through `inspectLocalProject` alone.
 *
 * Choosing the folder is the person's answer to each provider's own folder
 * question, so it is recorded with every provider. The folder itself is handed
 * over, not `project.path`, which is what Git reports there. It remains best-effort
 * because a failed write must not make an otherwise usable folder impossible to
 * open: that provider then asks for itself.
 */
export async function createLocalProject(
	path: string,
	beforeTrust?: (project: Project) => Promise<void>,
): Promise<Project> {
	const directory = await inspectLocalDirectory(path);
	const project = await inspectLocalProject(directory);
	await beforeTrust?.(project);
	await trustProjectFolder(directory).catch(() => undefined);
	return project;
}

/** Why a server didn't take that the person trusts the folder they added. */
export type ProjectTrustRefusal =
	| "other_app"
	| "unconfirmed_server"
	| "late_answer"
	| "no_host_key"
	| "older_server"
	| "other_window"
	| "shared_folder"
	| "home_folder"
	| "failed";

export interface UntrustedProject {
	readonly reason: ProjectTrustRefusal;
	/** The server's Dure backend, where it is known. */
	readonly profileId?: string;
}

const TRUST_REFUSALS: Readonly<Record<string, ProjectTrustRefusal>> = {
	folder_trust_answer_expired: "late_answer",
	folder_trust_folder_shared: "shared_folder",
	folder_trust_home_folder: "home_folder",
	backend_transport_capability_missing: "older_server",
	backend_transport_host_key_not_pinned: "no_host_key",
	full_window_required: "other_window",
};

function trustRefusal(cause: unknown): ProjectTrustRefusal {
	if (goesByOtherApp(cause)) return "other_app";
	if (unpinnedServer(cause)) return "unconfirmed_server";
	const code = asRecord(cause)?.code;
	return (typeof code === "string" ? TRUST_REFUSALS[code] : undefined) ?? "failed";
}

/** Whether nothing was left to record: every provider on the server trusts the
 * folder already. Not where it can't be asked. */
async function alreadyTrusted(profileId: string, folder: string): Promise<boolean> {
	try {
		return (await readServerProjectTrust(profileId, [folder])).trusted.includes(folder);
	} catch (error) {
		console.error("[project trust]", profileId, error);
		return false;
	}
}

/**
 * The person added `project`, on a server: its backend is told that they trust
 * the folder, as `createLocalProject` does here. A server without a Dure backend
 * has none to tell. The project stays where it fails: a start there asks first,
 * and the answer says why, so that the person hears of it now.
 */
export async function trustAddedServerProject(
	project: Project,
	hosts: readonly SshHostConfig[],
): Promise<UntrustedProject | null> {
	if (project.sshHostId === undefined) return null;
	let profileId: string | undefined;
	try {
		const backend = await resolveSshHostDureBackendRouteAuthority(project.sshHostId, hosts);
		profileId = backend?.profileId;
		if (profileId) await trustServerProjects(profileId, [project.path]);
		return null;
	} catch (error) {
		console.error("[project trust]", project.sshHostId, error);
		if (profileId && (await alreadyTrusted(profileId, project.path))) return null;
		return { reason: trustRefusal(error), profileId };
	}
}
