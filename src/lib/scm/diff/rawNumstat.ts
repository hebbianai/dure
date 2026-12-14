import type { DiffFileStat } from "@/lib/ipc";

/** A count, or `null` for a binary file's `-`: absent, not zero, because
 * `+0 −0` reads as "unchanged" for a file that changed. */
function count(token: string): number | null {
	if (token === "-") return null;
	const value = Number.parseInt(token, 10);
	return Number.isInteger(value) && value >= 0 ? value : null;
}

/**
 * The files of one `git diff [--raw] --numstat -z -M` answer, given as its
 * NUL-delimited tokens. The same reading as the local reader's
 * `parse_raw_numstat` (`crates/dure-app/source-control/src/numstat.rs`).
 *
 * A raw record (`:<modes> <shas> <status>` then the path, or the old and new
 * path for a rename or copy) gives a path its status letter. A numstat record
 * (`ADD\tDEL\tPATH`, or `ADD\tDEL\t` then the old and new path for a rename or
 * copy) gives its counts. Without a raw record a row reads as modified, or as
 * renamed in the rename form. Throws on a record cut short, so a truncated
 * answer never shifts every following file by one.
 */
export function parseRawNumstat(tokens: readonly string[]): DiffFileStat[] {
	const statuses = new Map<string, string>();
	const rows: DiffFileStat[] = [];
	const take = (index: number): string => {
		const token = tokens[index];
		if (token === undefined) throw new Error("Truncated numstat record");
		return token;
	};
	for (let index = 0; index < tokens.length; index += 1) {
		const token = take(index);
		if (token === "") continue;
		if (token.startsWith(":")) {
			const fields = token.trim().split(/\s+/);
			const letter = fields[fields.length - 1]?.[0] ?? "M";
			if (letter === "R" || letter === "C") index += 1;
			index += 1;
			statuses.set(take(index), letter);
			continue;
		}
		// The path is everything after the second tab: with -z a tab in a name
		// stays a tab.
		const first = token.indexOf("\t");
		const second = first === -1 ? -1 : token.indexOf("\t", first + 1);
		if (second === -1) throw new Error(`Invalid numstat record: ${token}`);
		const added = token.slice(0, first);
		const deleted = token.slice(first + 1, second);
		const path = token.slice(second + 1);
		if (path.length > 0) {
			rows.push({
				path,
				oldPath: null,
				added: count(added),
				deleted: count(deleted),
				status: "M",
			});
			continue;
		}
		const oldPath = take(index + 1);
		const newPath = take(index + 2);
		rows.push({
			path: newPath,
			oldPath,
			added: count(added),
			deleted: count(deleted),
			status: "R",
		});
		index += 2;
	}
	return rows.map((row) => ({
		...row,
		status: statuses.get(row.path) ?? row.status,
	}));
}
