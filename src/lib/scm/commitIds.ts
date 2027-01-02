/** Up to three short IDs, enough to say which commits a warning is about.
 * `count` can be larger than the list. */
export function shortCommitIds(commits: readonly string[], count: number): string {
	const named = commits.slice(0, 3);
	return named.map((id) => id.slice(0, 8)).join(", ") + (count > named.length ? ", …" : "");
}
