/**
 * A path as a person reads it: under their home folder, from `~`. For display
 * only; path identity everywhere else stays absolute.
 */
export function pathFromHome(path: string, home: string | null): string {
	if (!home) return path;
	if (path === home) return "~";
	return path.startsWith(`${home}/`) ? `~${path.slice(home.length)}` : path;
}
