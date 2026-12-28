import { describe, expect, it } from "vitest";
import type { DirectConversation } from "@/lib/team/direct/directConversations";
import { reviewLine, workReviewSource } from "@/lib/work/workReview";
import type { Agent, Project } from "@/types";

const project: Project = { id: "p", kind: "ssh", sshHostId: "host", name: "test", path: "/repo", isRepo: true };
const agent: Agent = {
	id: "a", name: "dev", projectId: "p", provider: "codex", worktreePath: "/repo", branch: "test",
	sessionId: "s", sessionKind: "pty",
	runtimeBinding: {
		schemaVersion: 1, runtime: "hmux_managed_v1", source: "ssh", hostId: "host",
		backendProfileId: "server", commandBridgeNonce: "fixture", sessionId: "s", workspaceId: "w", createIdempotencyKey: "k",
	},
};
const direct: DirectConversation = {
	key: "server\ndm", conversation: "dm", kind: "dm", with: [{ kind: "agent", principal: "dev", agentId: "a" }],
	newest: { seq: 1, atMs: 5, author: "dev", text: "", files: 0 },
	unread: 0, lastReadSeq: 1, source: { profile: "server" }, notSent: false,
};

describe("the review of the agent in a Work conversation", () => {
	it("never substitutes a different host for a checkout without a conversation", () => {
		expect(workReviewSource(agent, project)).toEqual({ hostId: "host", cwd: "/repo", sessionId: "s" });
		expect(workReviewSource(agent, { ...project, kind: "local", sshHostId: undefined })).toBeUndefined();
		expect(workReviewSource(agent, { ...project, sshHostId: undefined })).toBeUndefined();
		expect(workReviewSource(agent, { ...project, sshHostId: "wrong" })).toBeUndefined();
	});

	it("uses the exact host, even when two agents share their id and folder name", () => {
		const local = { ...agent, runtimeBinding: undefined };
		const localProject = { ...project, kind: "local" as const, sshHostId: undefined };
		expect(workReviewSource(agent, project, direct)).toEqual({ hostId: "host", cwd: "/repo", sessionId: "s" });
		expect(workReviewSource(local, localProject, direct)).toBeUndefined();
		expect(workReviewSource(local, localProject, { ...direct, source: { profile: "local" } })).toEqual({
			cwd: "/repo", sessionId: "s",
		});
		expect(workReviewSource(agent, localProject, direct)).toBeUndefined();
		expect(workReviewSource(agent, { ...project, sshHostId: undefined }, direct)).toBeUndefined();
		expect(workReviewSource(agent, { ...project, sshHostId: "wrong" }, direct)).toBeUndefined();
		expect(workReviewSource(agent, { ...project, isRepo: false }, direct)).toBeUndefined();
		expect(workReviewSource(agent, project, { ...direct, with: [] })).toBeUndefined();
	});

	it("quotes the old line of a deletion and the new line of an addition across hunks", () => {
		const patch = ["--- a/t", "+++ b/t", "@@ -9,2 +10,2 @@", " same", "-gone", "+here", "@@ -32 +44 @@", "+next"].join("\n");
		expect(reviewLine("t", patch, 3)).toBeUndefined();
		expect(reviewLine("t", patch, 5)?.text).toBe("t:10\n> -gone");
		expect(reviewLine("t", patch, 6)?.text).toBe("t:11\n> +here");
		expect(reviewLine("t", patch, 8)?.text).toBe("t:44\n> +next");
		expect(reviewLine("t", patch, 9)).toBeUndefined();
	});
});
