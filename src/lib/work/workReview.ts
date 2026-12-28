import { agentManagerBackendProfileId } from "@/lib/agents/agentBackendProfile";
import { classifyDiffLine } from "@/lib/scm/diff/diffReview";
import { parseHunkHeader } from "@/lib/scm/diff/diffSplitView";
import type { DirectConversation } from "@/lib/team/direct/directConversations";
import type { Agent, Project } from "@/types";

/** Use the row's agent and the project's host together. A missing SSH
 * route must never become a read of a same-named folder on this computer. */
export function workReviewSource(agent?: Agent, project?: Project, direct?: DirectConversation) {
	if (!agent?.worktreePath.trim() || !project?.isRepo || project.id !== agent.projectId) return;
	if (direct) {
		if (direct.kind !== "dm" || direct.with.length !== 1) return;
		const party = direct.with[0];
		if (party.kind !== "agent" || party.agentId !== agent.id || party.here === false) return;
		const profile = agentManagerBackendProfileId(agent) ?? (project.kind === "local" ? "local" : undefined);
		if (direct.source.profile !== profile) return;
	}
	const hostId = project.kind === "ssh" ? project.sshHostId : undefined;
	if (project.kind === "ssh" && !hostId?.trim()) return;
	const binding = agent.runtimeBinding;
	if (binding?.source === "ssh" && binding.hostId !== hostId) return;
	if (binding?.source === "local" && hostId) return;
	return { cwd: agent.worktreePath, hostId, sessionId: agent.sessionId };
}

/** The editor counts lines in the patch. Quote a source location instead,
 * using the old side for a deletion. Headers have no source line. */
export function reviewLine(file: string, patch: string, cursor: number) {
	let before: number | undefined;
	let after: number | undefined;
	const lines = patch.split("\n", cursor);
	for (const [index, line] of lines.entries()) {
		const hunk = parseHunkHeader(line);
		if (hunk) {
			before = hunk.oldStart;
			after = hunk.newStart;
			continue;
		}
		if (before === undefined || after === undefined) continue;
		const kind = classifyDiffLine(line);
		if (kind === "meta" || kind === "hunk" || !line) continue;
		if (index + 1 === cursor) {
			const number = kind === "del" ? before : after;
			return { number, text: `${file}:${number}\n> ${line}` };
		}
		if (kind !== "add") before++;
		if (kind !== "del") after++;
	}
}
