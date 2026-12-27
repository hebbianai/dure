import { describe, expect, it } from "vitest";
import type { NativeSearchItem } from "@/lib/search/nativeSearch";
import type { DirectConversation } from "@/lib/team/direct/directConversations";
import {
	fileMentionCandidates,
	fileMentionQueryAt,
	formatFileMention,
	insertFileMention,
	workFileSearchContext,
} from "@/lib/work/workFileMention";
import { managedAgentFixture, managedBindingFixture } from "@/test/agentFixtures";
import type { AgentRuntimeBindingV1, Project } from "@/types";

function sshBinding(hostId: string, backendProfileId: string): AgentRuntimeBindingV1 {
	return {
		...managedBindingFixture({ backendProfileId }),
		source: "ssh",
		hostId,
		createIdempotencyKey: `create-${hostId}`,
		commandBridgeNonce: `nonce-${hostId}`,
	};
}

function dm(profile: string, agentId: string): DirectConversation {
	return {
		key: `${profile}\nconv-1`,
		source: { profile },
		conversation: "conv-1",
		kind: "dm",
		with: [{ kind: "agent", principal: "p-agent", agentId, name: "Worker", here: true }],
		newest: { seq: 1, author: "p-agent", text: "hi", atMs: 1 },
		unread: 0,
		asking: 0,
	} as unknown as DirectConversation;
}

function fileItem(root: string, relativePath: string, source: "local" | "ssh" = "local", hostId?: string): NativeSearchItem {
	const path = `${root.replace(/\/+$/, "")}/${relativePath}`;
	return {
		id: `file:${source}:${hostId ?? ""}:${path}`,
		kind: "file",
		title: relativePath.split("/").pop() ?? relativePath,
		detail: `proj · ${relativePath}`,
		keywords: [path, root],
		action: { type: "open-file", path, source, hostId },
	};
}

describe("fileMentionQueryAt (#3326)", () => {
	it("returns undefined for empty prompt, bare @, and email addresses", () => {
		expect(fileMentionQueryAt("", 0)).toBeUndefined();
		expect(fileMentionQueryAt("@", 1)).toBeUndefined();
		expect(fileMentionQueryAt("check @", 7)).toBeUndefined();
		expect(fileMentionQueryAt("mail alice@example.com", 22)).toBeUndefined();
		expect(fileMentionQueryAt("a.b@c.io", 8)).toBeUndefined();
	});

	it("extracts ASCII, path, and non-ASCII queries at the caret", () => {
		expect(fileMentionQueryAt("@app", 4)).toEqual({ start: 0, end: 4, query: "app" });
		expect(fileMentionQueryAt("check @src/한글.md next", 16)).toEqual({
			start: 6,
			end: 16,
			query: "src/한글.md",
		});
		expect(fileMentionQueryAt("(@메모)", 4)).toEqual({
			start: 1,
			end: 4,
			query: "메모",
		});
	});
});

describe("insertFileMention (#3326)", () => {
	it("inserts relative references in place while preserving surrounding text and quoting spaces", () => {
		const plain = fileMentionQueryAt("Check @idx please", 10)!;
		expect(insertFileMention("Check @idx please", plain, "src/a/index.ts")).toEqual({
			text: "Check src/a/index.ts please",
			caret: 20,
		});

		const spaced = fileMentionQueryAt("Read @memo", 10)!;
		expect(insertFileMention("Read @memo", spaced, "문서/한글 메모.md")).toEqual({
			text: "Read `문서/한글 메모.md` ",
			caret: 19,
		});
		expect(formatFileMention("docs/my notes.md")).toBe("`docs/my notes.md`");
		expect(formatFileMention("docs/odd`name space.md")).toBe('"docs/odd`name space.md"');
	});
});

describe("fileMentionCandidates (#3326)", () => {
	it("keeps two identical basenames distinct by relative path and ranks basename hits first", () => {
		const context = { id: "ctx", root: "/work/repo" };
		const items = [
			fileItem("/work/repo", "src/components/index.ts"),
			fileItem("/work/repo", "src/lib/index.ts"),
			fileItem("/work/repo", "src/index/helper.ts"),
		];
		expect(
			fileMentionCandidates(context, items, "index.ts").map((each) => [each.basename, each.relativePath]),
		).toEqual([
			["index.ts", "src/lib/index.ts"],
			["index.ts", "src/components/index.ts"],
			["helper.ts", "src/index/helper.ts"],
		]);
	});
});

describe("workFileSearchContext (#3326)", () => {
	const localProject: Project = {
		id: "p-local",
		name: "dure",
		path: "/srv/dure",
		kind: "local",
		isRepo: false,
	} as Project;
	const sshProjectA: Project = {
		id: "p-ssh-a",
		name: "dure",
		path: "/srv/dure",
		kind: "ssh",
		sshHostId: "host-a",
		isRepo: true,
	} as Project;
	const sshProjectB: Project = {
		id: "p-ssh-b",
		name: "dure",
		path: "/srv/dure",
		kind: "ssh",
		sshHostId: "host-b",
		isRepo: true,
	} as Project;

	it("distinguishes two hosts with identical paths and same agent IDs", () => {
		const agentA = managedAgentFixture({
			id: "worker-1",
			projectId: "p-ssh-a",
			worktreePath: "/srv/dure",
			runtimeBinding: sshBinding("host-a", "srv-a"),
		});
		const agentB = managedAgentFixture({
			id: "worker-1",
			projectId: "p-ssh-b",
			worktreePath: "/srv/dure",
			runtimeBinding: sshBinding("host-b", "srv-b"),
		});
		const hosts = [{ id: "host-a" }, { id: "host-b" }];
		const ctxA = workFileSearchContext(agentA, sshProjectA, dm("srv-a", "worker-1"), hosts);
		const ctxB = workFileSearchContext(agentB, sshProjectB, dm("srv-b", "worker-1"), hosts);
		expect(ctxA).toMatchObject({ source: "ssh", hostId: "host-a", root: "/srv/dure" });
		expect(ctxB).toMatchObject({ source: "ssh", hostId: "host-b", root: "/srv/dure" });
		expect(ctxA?.id).not.toBe(ctxB?.id);
	});

	it("never falls back to local when an SSH host route is lost or missing", () => {
		const agent = managedAgentFixture({
			id: "worker-1",
			projectId: "p-ssh-a",
			worktreePath: "/srv/dure",
			runtimeBinding: sshBinding("host-a", "srv-a"),
		});
		expect(
			workFileSearchContext(agent, sshProjectA, dm("srv-a", "worker-1"), [{ id: "host-b" }]),
		).toBeUndefined();
		expect(
			workFileSearchContext(
				agent,
				{ ...sshProjectA, sshHostId: undefined } as Project,
				dm("srv-a", "worker-1"),
			),
		).toBeUndefined();
	});

	it("works for non-repo local folders and returns undefined without a project", () => {
		const agent = managedAgentFixture({
			id: "worker-local",
			projectId: "p-local",
			worktreePath: "/srv/dure",
		});
		expect(
			workFileSearchContext(agent, localProject, dm("local", "worker-local")),
		).toMatchObject({ source: "local", root: "/srv/dure" });
		expect(workFileSearchContext(agent, undefined, dm("local", "worker-local"))).toBeUndefined();
	});
});
