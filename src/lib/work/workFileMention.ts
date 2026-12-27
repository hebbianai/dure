// `@` project-file picker for desktop Work direct conversations (#3326).
// Pure query parsing, context scoping, candidate projection, and in-place
// insertion. Searches only the active agent's checkout on its own computer,
// never falling back from a lost SSH route to a local folder.
import { agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import type { NativeSearchItem } from "@/lib/search/nativeSearch";
import type { NativeSearchFileContext } from "@/lib/search/nativeSearchCatalog";
import type { DirectConversation } from "@/lib/team/direct/directConversations";
import type { MentionQuery } from "@/lib/team/mentionQuery";
import type { Agent, Project, SshHostConfig } from "@/types";

export interface WorkFileMentionCandidate {
	readonly id: string;
	readonly basename: string;
	readonly relativePath: string;
}

/** Matches `@` followed by at least one non-whitespace, non-`@` character at
 * the caret. Requires a non-word boundary before `@` so email addresses such
 * as `alice@example.com` never trigger a file search, and rejects a bare `@`
 * or an empty draft so neither causes a scan. */
const FILE_MENTION_QUERY = /(^|[^\p{L}\p{N}_.@-])@([^\s@]{1,120})$/u;

export function fileMentionQueryAt(
	text: string,
	caret: number,
): MentionQuery | undefined {
	if (caret <= 0 || caret > text.length) return undefined;
	const windowStart = Math.max(0, caret - 140);
	const match = FILE_MENTION_QUERY.exec(text.slice(windowStart, caret));
	if (!match) return undefined;
	const query = match[2];
	return { start: caret - query.length - 1, end: caret, query };
}

/** Resolves the single explicit local or SSH checkout context for `@` file
 * search in a Work direct conversation. Returns `undefined` when the agent has
 * no matching project, when a direct conversation belongs to another agent or
 * backend, or when an SSH project's host route is missing or disagrees with
 * the agent's binding — never falling back to a local path. */
export function workFileSearchContext(
	agent?: Agent,
	project?: Project,
	direct?: DirectConversation,
	sshHosts?: readonly Pick<SshHostConfig, "id">[],
): NativeSearchFileContext | undefined {
	const root = agent?.worktreePath.trim();
	if (!root || !agent || !project || project.id !== agent.projectId) {
		return undefined;
	}
	const profile =
		agentManagerBackendProfileId(agent) ??
		(project.kind === "local" ? "local" : undefined);
	if (direct) {
		if (direct.kind !== "dm" || direct.with.length !== 1) return undefined;
		const party = direct.with[0];
		if (
			party.kind !== "agent" ||
			party.agentId !== agent.id ||
			party.here === false
		) {
			return undefined;
		}
		if (direct.source.profile !== profile) return undefined;
	}
	const hostId =
		project.kind === "ssh" ? project.sshHostId?.trim() || undefined : undefined;
	if (project.kind === "ssh") {
		if (!hostId) return undefined;
		if (sshHosts && !sshHosts.some((host) => host.id === hostId)) {
			return undefined;
		}
	}
	const binding = agent.runtimeBinding;
	if (binding?.source === "ssh" && binding.hostId !== hostId) return undefined;
	if (binding?.source === "local" && hostId) return undefined;

	const source: "local" | "ssh" = hostId ? "ssh" : "local";
	return {
		id: JSON.stringify([profile ?? "", agent.id, source, hostId ?? "", root]),
		label: project.name,
		root,
		source,
		...(hostId ? { hostId } : {}),
	};
}

/** Projects `searchNativeFiles` results for `context` into deduplicated
 * relative-path candidates, ranking exact basename matches before deeper path
 * hits so identical basenames remain distinct by their relative path. */
export function fileMentionCandidates(
	context: Pick<NativeSearchFileContext, "id" | "root">,
	items: readonly NativeSearchItem[],
	query: string,
	limit = 12,
): WorkFileMentionCandidate[] {
	const prefix = `${context.root.replace(/\/+$/, "")}/`;
	const needle = query.trim().toLowerCase();
	const seen = new Set<string>();
	const candidates: WorkFileMentionCandidate[] = [];
	for (const item of items) {
		if (item.action.type !== "open-file") continue;
		const fullPath = item.action.path;
		const relativePath = fullPath.startsWith(prefix)
			? fullPath.slice(prefix.length)
			: fullPath;
		if (!relativePath || seen.has(relativePath)) continue;
		seen.add(relativePath);
		const basename = relativePath.split("/").pop() ?? relativePath;
		candidates.push({
			id: `${context.id}:${relativePath}`,
			basename,
			relativePath,
		});
	}
	const rank = (candidate: WorkFileMentionCandidate) => {
		const base = candidate.basename.toLowerCase();
		if (base === needle) return 0;
		if (base.startsWith(needle)) return 1;
		if (base.includes(needle)) return 2;
		return 3;
	};
	return candidates
		.sort(
			(left, right) =>
				rank(left) - rank(right) ||
				left.relativePath.length - right.relativePath.length ||
				left.relativePath.localeCompare(right.relativePath),
		)
		.slice(0, limit);
}

/** Formats a relative file reference for insertion into a message draft.
 * Paths with spaces are wrapped in backticks (or double quotes if the path
 * contains a backtick) so the reference stays intact. */
export function formatFileMention(relativePath: string): string {
	if (!/\s/.test(relativePath)) return relativePath;
	return relativePath.includes("`")
		? `"${relativePath}"`
		: `\`${relativePath}\``;
}

/** Replaces the active `@query` span with the formatted relative reference,
 * preserving surrounding draft text and placing the caret after the insertion. */
export function insertFileMention(
	text: string,
	query: MentionQuery,
	relativePath: string,
): { text: string; caret: number } {
	const formatted = formatFileMention(relativePath);
	const after = text.slice(query.end);
	const trailingSpace = after.length > 0 && /^\s/.test(after) ? "" : " ";
	const inserted = `${formatted}${trailingSpace}`;
	return {
		text: text.slice(0, query.start) + inserted + after,
		caret: query.start + inserted.length,
	};
}
