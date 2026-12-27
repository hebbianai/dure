import { projectIndexFor, type ProjectPathRecord } from "@/lib/spaces/projectIndex";

export interface RepositorySpaceRow {
	readonly projectId?: string;
	/** The project its repository is listed under (ProjectIndex.repositoryId);
	 *  its own when absent. */
	readonly repositoryId?: string;
	readonly projectName: string;
	readonly hostId?: string;
}
/**
 * Repository remoteness comes from the project record, not from whichever panes
 * happen to be open. A row carries `hostId` only for ssh panes and remote-session
 * agents, so a plain local terminal opened on a remote repository would otherwise
 * make the group look local until a remote pane joins it.
 */
export function repositoryRemoteHostId<Row extends RepositorySpaceRow>(
	group: SpaceRepositoryGroup<Row>,
	projects: readonly ProjectPathRecord[],
): string | undefined {
	const projectId = group.projectId ?? group.spaces.find((space) => space.projectId)?.projectId;
	const index = projectIndexFor(projects);
	const project = projectId ? index.byId.get(projectId) : undefined;
	// With copies on several computers the rows name theirs.
	if (project && index.onSeveralComputers(project.id)) return undefined;
	// 기록이 있으면 그 기록이 끝이다 — 로컬로 등록된 저장소는 어떤 pane이
	// 붙어 있든 로컬이다. pane 폴백은 등록된 기록이 아예 없는 그룹 전용이고,
	// 빈 문자열 sshHostId는 식별자가 아니므로 없는 것으로 본다.
	if (project) return project.sshHostId || undefined;
	return group.spaces.find((space) => space.hostId)?.hostId;
}

export interface SpaceRepositoryGroup<Row extends RepositorySpaceRow> {
	readonly key: string;
	readonly label: string;
	/** The registered project the group stands for, when it stands for one —
	 *  a location group (unregistered folder) has none. Lets a group with no
	 *  rows still name where a new session starts. */
	readonly projectId?: string;
	readonly spaces: readonly Row[];
}

/** Repository identity of one row: the registered project when there is one,
 *  otherwise the (host, location label) pair. The one key every grouping and
 *  per-repository rollup in the Spaces pane agrees on. */
export function spaceRepositoryGroupKey(row: RepositorySpaceRow): string {
	const repositoryId = row.repositoryId ?? row.projectId;
	return repositoryId
		? repositoryGroupKeyForProject(repositoryId)
		: JSON.stringify(["location", row.hostId ?? null, row.projectName]);
}

/**
 * Repository group order follows the first visible pane. Pane order inside a
 * group stays identical to Dockview order, so runtime state changes never move
 * a row under the pointer.
 */
export function groupSpacesByRepository<Row extends RepositorySpaceRow>(
	spaces: readonly Row[],
): readonly SpaceRepositoryGroup<Row>[] {
	const groups = new Map<
		string,
		{ key: string; label: string; projectId?: string; spaces: Row[] }
	>();

	for (const space of spaces) {
		const key = spaceRepositoryGroupKey(space);
		const group = groups.get(key) ?? {
			key,
			label: space.projectName,
			projectId: space.projectId,
			spaces: [],
		};
		group.spaces.push(space);
		groups.set(key, group);
	}

	return [...groups.values()];
}

function repositoryGroupKeyForProject(projectId: string): string {
	return JSON.stringify(["project", projectId]);
}
