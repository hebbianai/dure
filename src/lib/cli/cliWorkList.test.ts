// @vitest-environment jsdom

import { beforeEach, describe, expect, it, vi } from "vitest";
import type { DirectConversation } from "@/lib/team/direct/directConversations";
import { workListCommand } from "@/lib/cli/cliWorkList";
import { type ListAgent, workConversationList } from "@/lib/work/conversationList";
import { workShortIds } from "@/lib/work/workIdentity";
import { clearWorkReminder } from "@/lib/work/workListActions";
import { useWorkListChoices, workListStorage } from "@/lib/work/workListStore";
import { noChoices } from "@/lib/work/workSections";

const backend = vi.hoisted(() => ({
	command: vi.fn(),
	heardReadMark: vi.fn(),
	shareReadMark: vi.fn(),
}));
vi.mock("@/lib/team/direct/appDirectConversations", () => ({
	directConversations: () => ({
		workspaceOf: (profile: string) => profile === "server" ? { organization: "one", client: backend } : undefined,
		heardReadMark: backend.heardReadMark,
	}),
}));
vi.mock("@/lib/team/readMarkSharing", () => ({ shareReadMark: backend.shareReadMark }));
vi.mock("@/lib/agents/needsPersonFacts", () => ({}));
vi.mock("@/lib/agents/agentAttentionStore", () => ({}));
vi.mock("@/lib/agents/relations/agentRelationFacts", () => ({}));
vi.mock("@/lib/work/workListAgents", () => ({}));
const app = vi.hoisted(() => ({
	projects: [
		{ id: "p-web", name: "web-app", path: "/repo/web-app", repositoryKey: "example.com/team/web-app" },
		{ id: "p-web-on-server", name: "web-app", path: "/srv/web-app", sshHostId: "server", repositoryKey: "example.com/team/web-app" },
	],
}));
vi.mock("@/store", () => ({ useStore: { getState: () => ({ pinnedPanes: {}, projects: app.projects }) } }));

const conversation = "dm-0123456789abcdef";
const agentId = "agent-01234567aaaaaaaa";
function direct(profile: string, seq = 1): DirectConversation {
	return {
		key: profile + conversation,
		source: { profile },
		conversation,
		kind: "dm",
		with: [{ principal: "them", kind: "agent", agentId }],
		newest: { seq, atMs: 42, author: "them", text: "private words", files: 0 },
		unread: seq,
		lastReadSeq: 0,
		notSent: false,
	};
}

describe("Work list controls", () => {
	let directs: DirectConversation[];
	let agents: (ListAgent & { app: { projectId: string } })[];
	const list = () => workConversationList(agents, directs);
	const rows = () => list().rows;
	const run = (operation: string, params = {}) =>
		workListCommand({ schemaVersion: 1, operation, id: "012345678", profile: "server", ...params }, list);

	beforeEach(async () => {
		vi.clearAllMocks();
		directs = [direct("local"), direct("server")];
		agents = [];
		useWorkListChoices.setState(noChoices);
		await workListStorage.flush();
	});

	it("uses a short conversation ID, qualifies matching rows and returns no message text", async () => {
		expect(workShortIds(rows())(conversation)).toBe("012345678");
		await expect(run("hide", { profile: undefined })).rejects.toThrow("--profile");
		await expect(run("get", { id: "01234" })).rejects.toThrow("No such");
		await expect(run("hide", { id: "agent-012345" })).resolves.toMatchObject({ rows: [{ hidden: true }] });
		const list = await run("list", { profile: undefined });
		expect(list.rows.map((r) => [r.profile, r.hidden])).toEqual([["local", false], ["server", true]]);
		expect(JSON.stringify(list)).not.toContain("private words");
		expect((await run("restore")).rows[0].hidden).toBe(false);
	});

	it("lists the rows in the list's order, each with where it stands in it", async () => {
		const listed = (id: string, projectId: string, profile = "local") => ({
			id, profile, managed: false, leads: false, needsPerson: false, session: "live" as const, app: { projectId },
		});
		agents = [
			listed("agent-web-aaaaaaaa", "p-web"),
			listed("agent-copy-aaaaaaaa", "p-web-on-server", "server"),
			listed("agent-release-aaaaaaaa", "p-web"),
			listed("agent-elsewhere-aaaaaaaa", "p-gone"),
			listed("agent-hidden-aaaaaaaa", "p-web"),
		];
		directs = [direct("local")];
		const change = (operation: string, id: string, params = {}) =>
			workListCommand({ schemaVersion: 1, operation, id, profile: "local", ...params }, list);
		await change("move", "agent-release-aaaaaaaa", { section: "Release" });
		await change("hide", "agent-hidden-aaaaaaaa");

		const answer = await run("list", { profile: undefined });
		expect(answer.rows.map((row) => [row.agentId, row.place])).toEqual([
			// Unread words stay on top, out of their group.
			[agentId, { kind: "waiting" }],
			["agent-release-aaaaaaaa", { kind: "section", name: "Release" }],
			// This computer's copy and the server's are one repository: one group.
			["agent-web-aaaaaaaa", { kind: "project", name: "web-app" }],
			["agent-copy-aaaaaaaa", { kind: "project", name: "web-app" }],
			["agent-elsewhere-aaaaaaaa", { kind: "other" }],
			["agent-hidden-aaaaaaaa", { kind: "not_shown" }],
		]);
		// One backend's rows keep their places; a row asked for by itself has none to say.
		expect((await run("list")).rows.map((row) => row.place)).toEqual([{ kind: "project", name: "web-app" }]);
		expect((await change("get", "agent-web-aaaaaaaa")).rows[0]).not.toHaveProperty("place");
	});

	it("persists a section for a remote conversation with no app agent, then ungroups it", async () => {
		await run("move", { section: "  Release  " });
		expect(localStorage.getItem("agent-ide-work-list")).toContain("Release");
		await useWorkListChoices.persist.rehydrate();
		expect((await run("get")).rows[0].section).toBe("Release");
		expect((await run("get", { profile: "local" })).rows[0].section).toBeUndefined();
		await expect(run("move", { section: "bad\nname" })).rejects.toThrow("section name");
		expect((await run("ungroup")).rows[0].section).toBeUndefined();
		expect(backend.command).not.toHaveBeenCalled();
	});

	it("reports a message arriving during a read and advances only through the one seen", async () => {
		backend.command.mockImplementationOnce(async () => {
			directs[1] = direct("server", 2);
			return { reply: "done" };
		});
		expect((await run("read")).rows[0].unread).toBe(true);
		expect(backend.command).toHaveBeenCalledWith("one", { do: "mark_read", conversation, seq: 1 });
		expect(backend.heardReadMark).toHaveBeenCalledWith("server", conversation, 1);
		expect(backend.shareReadMark).toHaveBeenCalledWith({ organization: "one", conversation, seq: 1 });
	});

	it("does not report a read after refusal or disconnection", async () => {
		backend.command.mockResolvedValueOnce({ refused: true });
		await expect(run("read")).rejects.toThrow("mark");
		await expect(run("read", { profile: "local" })).rejects.toThrow("Reconnect");
		expect(backend.shareReadMark).not.toHaveBeenCalled();
		expect(backend.heardReadMark).not.toHaveBeenCalled();
	});

	it("keeps a manual unread reminder local and resurfaces new work", async () => {
		directs[1] = { ...directs[1], unread: 0, lastReadSeq: 1 };
		expect((await run("unread")).rows[0].unread).toBe(true);
		expect((await run("read")).rows[0].unread).toBe(false);
		await run("hide");
		directs[1] = { ...directs[1], asking: 1 };
		expect((await run("get")).rows[0].hidden).toBe(false);
		await expect(run("hide")).rejects.toThrow("attention");
		directs[1] = direct("server", 2);
		expect((await run("get")).rows[0].hidden).toBe(false);
		expect(backend.command).not.toHaveBeenCalled();
	});

	it("opening a row only clears the local reminder for the message opened", async () => {
		directs[1] = { ...directs[1], unread: 0, lastReadSeq: 1 };
		const first = rows().find((row) => row.direct?.source.profile === "server");
		if (!first) throw new Error("Missing server row");
		directs[1] = { ...direct("server", 2), unread: 0, lastReadSeq: 2 };
		await run("unread");
		clearWorkReminder(first);
		expect((await run("get")).rows[0].unread).toBe(true);
		for (const current of rows()) clearWorkReminder(current);
		expect((await run("get")).rows[0].unread).toBe(false);
		expect(backend.command).not.toHaveBeenCalled();
	});
});
