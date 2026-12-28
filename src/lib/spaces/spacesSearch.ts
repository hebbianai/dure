export function normalizeSpacesQuery(query: string): string {
	return query.trim().toLocaleLowerCase();
}

export function matchesSpacesQuery(
	normalizedQuery: string,
	parts: readonly (string | null | undefined)[],
): boolean {
	if (!normalizedQuery) return true;
	return parts
		.filter(Boolean)
		.join("\n")
		.toLocaleLowerCase()
		.includes(normalizedQuery);
}

/** 열린 세션 행 — 화면(detail)은 활동이 경로를 대체하지만 검색은 경로·cwd로도
 *  찾혀야 한다. title은 행 재설계 후 안정된 표시 이름이다. */
export function openSpaceRowSearchParts(row: {
	title: string;
	detail: string;
	projectName: string;
	provider: string | null | undefined;
	cwd: string;
	relativePath?: string;
	branch?: string;
	hostLabel?: string;
	hostId?: string;
	path?: string;
}): (string | null | undefined)[] {
	return [
		row.title,
		row.detail,
		row.projectName,
		row.provider,
		row.cwd,
		row.relativePath,
		row.branch,
		row.hostLabel,
		row.hostId,
		row.path,
	];
}
