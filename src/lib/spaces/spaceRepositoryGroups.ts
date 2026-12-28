interface RepositorySpaceRow {
	readonly projectId?: string;
	/** The project its repository is listed under (ProjectIndex.repositoryId);
	 *  its own when absent. */
	readonly repositoryId?: string;
	readonly projectName: string;
	readonly hostId?: string;
}

interface SpaceRepositoryGroup<Row extends RepositorySpaceRow> {
	readonly key: string;
	readonly label: string;
	readonly spaces: readonly Row[];
}

/** Repository identity of one row: the registered project when there is one,
 *  otherwise the (host, location label) pair. */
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
		{ key: string; label: string; spaces: Row[] }
	>();

	for (const space of spaces) {
		const key = spaceRepositoryGroupKey(space);
		const group = groups.get(key) ?? {
			key,
			label: space.projectName,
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
