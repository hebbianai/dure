import { describe, expect, it, vi } from "vitest";
import type { TeamAnswer, TeamQuery, TeamRefused, TeamWatched } from "@/lib/team/client/contract";
import type { TeamClient } from "@/lib/team/client/teamClient";
import { serverWorkspaceClient } from "@/lib/team/direct/serverWorkspaceClient";
import type { TeamRecentConversation } from "@/lib/team/teamModel";

const row = (at: number): TeamRecentConversation => ({
	conversation: `cnv-${at}`,
	kind: "dm",
	with: [{ principal: `prn-${at}`, kind: "agent", agentId: `agent-${at}`, name: `agent ${at}` }],
	newest: { seq: at, atMs: 1_000 - at, author: `prn-${at}`, text: "hi", files: 0 },
	unread: at % 2,
	lastReadSeq: at - 1,
});

/** A server that holds `count` conversations and answers what a server is
 * asked. */
function server(count: number) {
	const rows = Array.from({ length: count }, (_, at) => row(at + 1));
	const asked: TeamQuery[] = [];
	const watchers: ((watched: TeamWatched) => unknown)[] = [];
	const stopped = vi.fn();
	const client = {
		query: async (_organization: string, query: TeamQuery): Promise<TeamAnswer | TeamRefused> => {
			asked.push(query);
			if (query.read === "recent") {
				const from = query.after ? rows.findIndex((each) => each.conversation === query.after?.conversation) + 1 : 0;
				const items = rows.slice(from, from + query.limit);
				const last = items[items.length - 1];
				return {
					answer: "recent",
					items,
					...(from + items.length < rows.length ? { next: { atMs: last.newest.atMs, conversation: last.conversation } } : {}),
				};
			}
			if (query.read === "timeline") return { answer: "messages", messages: [], more: false };
			if (query.read === "people") return { answer: "people", people: [] };
			throw new Error(`asked of a server: ${query.read}`);
		},
		hello: async () => {
			throw new Error("asked of a server: hello");
		},
		watch: (_organization: string, onWatched: (watched: TeamWatched) => unknown) => {
			watchers.push(onWatched);
			return stopped;
		},
	} as unknown as TeamClient;
	return { asked, client, watchers, stopped };
}

const facts = (held = 0, files = false) => ({ person: "prn-me", held: () => held, files: () => files });
const conversation = { scope: { in: "organization", id: "org" }, kind: "conversation", id: "cnv-1" } as const;

describe("a server's workspace, as the view of a conversation reads it", () => {
	it("lists the person's conversations with its agents, from what a server is asked", async () => {
		const there = server(2);
		const { client } = serverWorkspaceClient(there.client, facts());
		expect(await client.query("org", { read: "conversations", limit: 100 })).toEqual({
			answer: "conversations",
			items: [
				{
					conversation: { id: "cnv-1", kind: "dm", visibility: "private", parties: ["prn-me", "prn-1"], lastSeq: 1 },
					lastReadSeq: 0,
					unread: 1,
					mentions: 0,
				},
				{
					conversation: { id: "cnv-2", kind: "dm", visibility: "private", parties: ["prn-me", "prn-2"], lastSeq: 2 },
					lastReadSeq: 1,
					unread: 0,
					mentions: 0,
				},
			],
		});
		expect(there.asked).toEqual([{ read: "recent", kinds: ["dm"], limit: 50 }]);
	});

	it("lists as many as the list holds, so each one the person can pick is in it, and a page when it holds fewer", async () => {
		const there = server(130);
		const listed = async (held: number) => {
			const answer = await serverWorkspaceClient(there.client, facts(held)).client.query("org", { read: "conversations", limit: 100 });
			return "answer" in answer && answer.answer === "conversations" ? answer.items.length : answer;
		};
		expect(await listed(0)).toBe(50);
		expect(await listed(120)).toBe(130);
		expect(await listed(51)).toBe(100);
	});

	it("says a refusal of the list as the server gave it", async () => {
		const refused: TeamRefused = { refused: { reason: "unavailable" } };
		const client = { query: async () => refused } as unknown as TeamClient;
		expect(await serverWorkspaceClient(client, facts()).client.query("org", { read: "conversations", limit: 100 })).toBe(refused);
	});

	it("grants what this app sends a server: the person's words, and files where it keeps them", async () => {
		const there = server(1);
		const granted = (files: boolean, resource: Extract<TeamQuery, { read: "granted" }>["resource"]) =>
			serverWorkspaceClient(there.client, facts(0, files)).client.query("org", { read: "granted", resource });
		expect(await granted(false, conversation)).toEqual({ answer: "granted", actions: ["message.post"] });
		expect(await granted(true, conversation)).toEqual({ answer: "granted", actions: ["message.post", "file.upload"] });
		expect(await granted(true, { ...conversation, kind: "organization", id: "org" })).toEqual({ answer: "granted", actions: [] });
		expect(there.asked).toEqual([]);
	});

	it("asks a server only what a server is asked", async () => {
		const there = server(1);
		const { client } = serverWorkspaceClient(there.client, facts());
		const timeline: TeamQuery = { read: "timeline", conversation: "cnv-1", range: "latest", limit: 50 };
		expect(await client.query("org", timeline)).toEqual({ answer: "messages", messages: [], more: false });
		expect(await client.query("org", { read: "people" })).toEqual({ answer: "people", people: [] });
		// As the app's own command would refuse them, without asking it.
		const refused = { refused: { reason: "not_allowed" } };
		expect(await client.query("org", { read: "channel_members", conversation: "cnv-1", limit: 50 })).toEqual(refused);
		expect(await client.query("org", { read: "messages", conversation: "cnv-1", range: "latest", limit: 50 })).toEqual(refused);
		expect(await client.hello("org")).toEqual(refused);
		expect(there.asked).toEqual([timeline, { read: "people" }]);
	});

	it("tells whoever watches to read again when the list holds more, until it stops watching", () => {
		const there = server(1);
		const { client, relist } = serverWorkspaceClient(there.client, facts());
		const heard = vi.fn();
		const stop = client.watch("org", heard);
		// The server's own pages reach it as they are.
		there.watchers[0]({ gap: false, events: [] });
		relist();
		expect(heard.mock.calls).toEqual([[{ gap: false, events: [] }], [{ gap: true, events: [] }]]);
		stop();
		expect(there.stopped).toHaveBeenCalledOnce();
		relist();
		expect(heard).toHaveBeenCalledTimes(2);
	});
});
