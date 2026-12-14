// Fork-point diff statistics for an SSH worktree. Mirrors the local
// `agent_diff_stat` Tauri command (`src-tauri/src/diff.rs`) closely enough
// that `badgeFromStat` sees the same shape: base ref detection, merge-base,
// ahead/behind, and three numstat views. Untracked files join the worktree
// patch through intent-to-add on a private index copy; the real remote index
// is never written. Paths are NUL-delimited, so they arrive exact; only the
// per-file status letter is coarser than the local command (M or R).

import type { AgentDiffStat, DiffFileStat } from "@/lib/ipc";
import { parseRawNumstat } from "@/lib/scm/diff/rawNumstat";
import {
	REMOTE_GIT_BASE_REF,
	REMOTE_GIT_PRELUDE,
	REMOTE_GIT_PRIVATE_INDEX,
	REMOTE_GIT_ROOT,
	RemoteGitOutput,
	remoteGitScriptCommand,
	sectionHeader,
} from "@/lib/scm/remoteGitScript";

const SECTIONS = ["committed", "worktree", "files"] as const;
type Section = (typeof SECTIONS)[number];

/** One POSIX `sh` script: a single SSH round trip per badge refresh. Each
 * numstat view is one NUL-framed section. */
const SCRIPT = `${REMOTE_GIT_PRELUDE}${REMOTE_GIT_ROOT}${REMOTE_GIT_BASE_REF}mb=$(g merge-base "$base" HEAD) || exit 4
ab=$(g rev-list --left-right --count "HEAD...$base") || exit 5
printf 'base %s\\nmerge-base %s\\nab %s\\n' "$base" "$mb" "$ab"
${REMOTE_GIT_PRIVATE_INDEX}section committed --numstat -z -M "$mb" HEAD || exit 7
section worktree --numstat -z -M HEAD || exit 8
section files --numstat -z -M "$mb" || exit 9
`;

/** The remote command for one worktree; the path travels as `$1`, never
 * interpolated into the script body. */
export function remoteDiffStatCommand(worktreePath: string): string {
	return remoteGitScriptCommand("dure-diff-stat", SCRIPT, [worktreePath]);
}

function parseDivergence(value: string): { ahead: number; behind: number } {
	const [ahead = "", behind = "", extra] = value.trim().split(/\s+/);
	if (!/^\d+$/.test(ahead) || !/^\d+$/.test(behind) || extra !== undefined) {
		throw new Error(`Invalid branch divergence result: ${value.trim()}`);
	}
	return { ahead: Number(ahead), behind: Number(behind) };
}

/** Parses the script's stdout. Throws when the header or a section is
 * missing so a truncated stream never becomes an all-clear badge. */
export function parseRemoteDiffStat(stdout: string): AgentDiffStat {
	let baseRef = "";
	let mergeBase = "";
	let divergence: { ahead: number; behind: number } | undefined;
	const sections: Partial<Record<Section, DiffFileStat[]>> = {};
	const output = new RemoteGitOutput(stdout);
	while (!output.done) {
		const line = output.line();
		if (line.startsWith("@")) {
			const header = sectionHeader(line);
			const section = SECTIONS.find((candidate) => candidate === header?.name);
			if (!header || !section) {
				throw new Error(`Invalid diff section header: ${line}`);
			}
			sections[section] = parseRawNumstat(output.tokens(header.count));
		} else if (line.startsWith("base ")) baseRef = line.slice(5).trim();
		else if (line.startsWith("merge-base ")) mergeBase = line.slice(11).trim();
		else if (line.startsWith("ab ")) divergence = parseDivergence(line.slice(3));
	}
	const { committed, worktree, files } = sections;
	if (
		!baseRef ||
		!mergeBase ||
		!divergence ||
		!committed ||
		!worktree ||
		!files
	) {
		throw new Error("Incomplete remote diff stat");
	}
	return {
		baseRef,
		mergeBase,
		committedFiles: committed,
		worktreeFiles: worktree,
		...divergence,
		files,
	};
}
