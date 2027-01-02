import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { WorkspaceStatus } from "@/lib/ipc/backendWorkspace";
import type { KeptPost, KeptPosts } from "@/lib/team/client/keptPosts";
import type { PersonalCalls } from "@/lib/team/client/personalTeamClient";
import type { FileCalls } from "@/lib/team/client/workspaceFiles";
import { createDirectConversations, type DirectConversationsOptions } from "@/lib/team/direct/directConversations";
import { writeFirst } from "@/lib/work/writeFirst";

const UNREACHED = { code: "team_unreachable" };
const NOW = 1_797_760_000_000;

interface Row {
	conversation: string;
	atMs: number;
	seq?: number;
	unread?: number;
	asking?: number;
	kind?: string;
	mine?: boolean;
	messagesWithdrawn?: boolean;
	messagesReceived?: boolean;
	messagesUnconfirmed?: boolean;
	text?: string;
}

/** What a watch tells of a message of `conversation`. */
const told = (event: "posted" | "edited" | "deleted", conversation: string) => ({
	event, conversation, id: `msg-${conversation}`, seq: 1, author: `prn-${conversation}`, body: "hi", createdAtMs: 1,
});

/** A backend with a list, as `hub_personal` passes
 * its answers on. */
function backend(name: string, rows: Row[] = []) {
	const there = {
		rows,
		down: false,
		says: {
			says: "open",
			workspace: { organization: `org-${name}`, person: `prn-me-${name}` },
			files: false,
		} as WorkspaceStatus,
		status: vi.fn(async (): Promise<WorkspaceStatus> => (there.down ? { says: "unreachable" } : there.says)),
		/** The time here, when this backend's clock runs ahead: a message is
		 * shown with no later one, and the next page's place keeps its own. */
		shownBy: Number.POSITIVE_INFINITY,
		open: vi.fn<DirectConversationsOptions["openWith"]>(),
		queries: [] as Record<string, unknown>[],
		/** What a search there finds: the conversation and time of each message. */
		hits: [] as { conversation: string; atMs: number }[],
		/** Every conversation there is searched. */
		complete: true,
		held: 0,
		calls: undefined as unknown as PersonalCalls & FileCalls,
		/** The held watch tells of something new, or ends with the connection. */
		tell: async (gap = false, quiet = false, events: readonly object[] = gap || quiet ? [] : [{ event: "members" }]) => {
			// One that answered just now is watched again a little later.
			if (watches.length === 0) await vi.advanceTimersByTimeAsync(1_000);
			const waiting = watches.splice(0);
			for (const { resolve, reject } of waiting) {
				if (there.down) reject(UNREACHED);
				else
					resolve({
						answer: {
							answer: "watched",
							with: { gap, events, cursor: `k${++cursor}` },
						},
					});
			}
			await vi.advanceTimersByTimeAsync(0);
		},
	};
	let cursor = 0;
	const watches: { resolve(page: unknown): void; reject(error: unknown): void }[] = [];
	there.calls = {
		query: async (query) => {
			const { after, limit = 1, read, agentId } = query as {
				after?: { atMs: number }; limit?: number; read: string; agentId?: string;
			};
			there.queries.push(query as Record<string, unknown>);
			if (there.down) throw UNREACHED;
			if (read === "search")
				return {
					answer: {
						answer: "found",
						with: {
							hits: there.hits.map(({ conversation, atMs }, index) => ({
								id: `msg-${index}`,
								conversation,
								seq: index + 1,
								author: `prn-${conversation}`,
								onBehalfOf: [],
								body: `said in ${conversation}`,
								mentions: [],
								clientId: `c-${index}`,
								createdAtMs: atMs,
							})),
							complete: there.complete,
						},
					},
				};
			if (read !== "recent" && read !== "direct_with") return { answer: { answer: "messages", with: { messages: [], more: false } } };
			const later = [...there.rows].sort((a, b) => b.atMs - a.atMs)
				.filter((row) => agentId === undefined ? !after || row.atMs < after.atMs : agentId === `agent-${row.conversation}`);
			const page = later.slice(0, limit);
			const last = page[page.length - 1];
			return {
				answer: {
					answer: "recent",
					with: {
						items: page.map(({ conversation, atMs, seq = 1, unread = 0, asking, kind = "dm", mine, messagesWithdrawn, messagesReceived, messagesUnconfirmed, text = "hi" }) => ({
							conversation,
							kind,
							with: [{ principal: `prn-${conversation}`, kind: "agent", agentId: `agent-${conversation}`, name: conversation }],
							newest: {
								seq,
								atMs: Math.min(atMs, there.shownBy),
								author: mine ? `prn-me-${name}` : `prn-${conversation}`,
								text,
								files: 0,
							},
							unread,
							messagesWithdrawn,
							messagesReceived,
							messagesUnconfirmed,
							lastReadSeq: 0,
							...(asking === undefined ? {} : { asking }),
						})),
						...(later.length > page.length ? { next: { atMs: last.atMs, conversation: last.conversation } } : {}),
					},
				},
			};
		},
		command: async () => ({ reply: { reply: "posted", seq: 1, notDelivered: [] } }),
		upload: async () => ({ upload: "0f1e" }),
		file: async () => ({ refused: { refused: "denied" } }),
		watch: (from) => {
			there.held += 1;
			if (there.down) return Promise.reject(UNREACHED);
			if (from === undefined) {
				return Promise.resolve({
					answer: { answer: "watched", with: { gap: true, events: [], cursor: `k${++cursor}` } },
				});
			}
			return new Promise((resolve, reject) => watches.push({ resolve, reject }));
		},
	};
	return there;
}

type Backend = ReturnType<typeof backend>;

function keeper(changed = () => {}): KeptPosts {
	let held: KeptPost[] = [];
	return {
		list: () => held,
		put: (post) => {
			held = [...held.filter((each) => each.clientId !== post.clientId), post];
			changed();
		},
		drop: (clientId) => {
			held = held.filter((each) => each.clientId !== clientId);
			changed();
		},
		onChange: () => () => {},
		alone: (work) => work(),
	};
}

function list(backends: Record<string, Backend>, extra: Partial<DirectConversationsOptions> = {}) {
	const shown = vi.fn();
	const hearing = new Set<() => void>();
	const tell = () => {
		for (const listener of hearing) listener();
	};
	const keepers = new Map(Object.keys(backends).map((profile) => [profile, keeper(tell)]));
	const made = createDirectConversations({
		status: (profile) => backends[profile].status(),
		calls: (profile) => backends[profile].calls,
		openWith: (profile, agentId) => backends[profile].open(profile, agentId),
		kept: (profile) => keepers.get(profile) ?? keeper(),
		onKept: (listener) => {
			hearing.add(listener);
			return () => hearing.delete(listener);
		},
		personName: "You",
		shown,
		...extra,
	});
	return { made, shown, keepers, hearing };
}

const sources = (...profiles: string[]) =>
	profiles.map((profile) => (profile === "local" ? { profile } : { profile, server: `${profile}-name` }));
const settle = () => vi.advanceTimersByTimeAsync(0);

beforeEach(() => {
	vi.useFakeTimers({ now: NOW });
	vi.spyOn(Math, "random").mockReturnValue(0);
});
afterEach(() => {
	vi.useRealTimers();
	vi.restoreAllMocks();
});

describe("the conversations with the person's agents", () => {
	it("finds the selected local DM once, then forgets it on a watch gap", async () => {
		const local = backend("local", Array.from({ length: 1_001 }, (_, i) => ({
			conversation: `dm-${i}`, atMs: NOW - i,
		})));
		local.status.mockResolvedValue({ ...local.says, directWith: true } as WorkspaceStatus);
		const { query } = local.calls;
		const lookups: unknown[] = [];
		local.calls.query = async (asked) => {
			if ((asked as { read: string }).read !== "direct_with") return query(asked);
			lookups.push(asked);
			return query({ read: "recent", limit: 1, after: { atMs: NOW - 999 } });
		};
		const { made } = list({ local });
		made.setSources(sources("local"));
		const stop = made.watch();
		await settle();
		const find = () => made.findWith("local", "agent-dm-1000");
		await Promise.all([find(), find()]);
		expect(lookups).toEqual([{ read: "direct_with", agentId: "agent-dm-1000" }]);
		expect(made.getState().rows).toHaveLength(51);
		const listed = await made.workspaceOf("local")?.client.query("org-local", { read: "conversations", limit: 100 });
		expect(listed).toMatchObject({ answer: "conversations", items: expect.arrayContaining([
			expect.objectContaining({ conversation: expect.objectContaining({ id: "dm-1000" }) }),
		]) });
		await local.tell(true);
		expect(made.getState().rows).toHaveLength(50);
		expect(local.open).not.toHaveBeenCalled();
		stop();
	});

	it("rechecks a distant unread DM after a gap until it was read elsewhere", async () => {
		const old = { conversation: "later", atMs: NOW - 9_000, unread: 1 };
		const local = backend("local", [
			...Array.from({ length: 50 }, (_, i) => ({ conversation: `new-${i}`, atMs: NOW - i })),
			old,
		]);
		local.status.mockResolvedValue({ ...local.says, directWith: true } as WorkspaceStatus);
		const { query } = local.calls;
		local.calls.query = async (asked) => (asked as { read: string }).read === "direct_with"
			? query({ read: "recent", limit: 1, after: { atMs: NOW - 8_999 } }) : query(asked);
		const { made } = list({ local });
		made.setSources(sources("local"));
		const stop = made.watch();
		await settle();
		await made.findWith("local", "agent-later");
		expect(made.getState().unread).toBe(1);
		await local.tell(true);
		expect(made.getState().unread).toBe(1);
		old.unread = 0;
		await local.tell(true);
		expect(made.getState().unread).toBe(0);
		expect(made.getState().rows.find((row) => row.conversation === "later")).toMatchObject({ unread: 0 });
		stop();
	});

	it("does not accept another agent's row as a missing conversation or as the answer", async () => {
		const build = backend("build", [{ conversation: "other", atMs: NOW }]);
		build.status.mockResolvedValue({ ...build.says, directWith: true } as WorkspaceStatus);
		const { query } = build.calls;
		build.calls.query = async (asked) => (asked as { read: string }).read === "direct_with"
			? query({ read: "recent", limit: 1 }) : query(asked);
		const { made } = list({ build });
		made.setSources(sources("build"));
		const stop = made.watch();
		await settle();
		expect(await made.findWith("build", "agent-mine")).not.toBe(true);
		expect(made.getState().rows.map((row) => row.conversation)).toEqual(["other"]);
		expect(build.open).not.toHaveBeenCalled();
		stop();
	});

	it("starts the quiet interval only after status confirms the server is there", async () => {
		const build = backend("build");
		build.calls.watch = vi.fn().mockRejectedValueOnce(UNREACHED).mockReturnValue(new Promise(() => {}));
		build.status.mockResolvedValueOnce(build.says).mockImplementationOnce(() =>
			new Promise((resolve) => setTimeout(() => resolve(build.says), 2_000)));
		const { made } = list({ build });
		made.setSources(sources("build"));
		const stop = made.watch();
		await vi.advanceTimersByTimeAsync(11_999);
		expect(made.getState().sources[0].state).toBe("waiting");
		await vi.advanceTimersByTimeAsync(1);
		expect(made.getState().sources[0].state).toBe("busy");
		stop();
	});

	it("never reports an outage across repeated eight-second status replies", async () => {
		const build = backend("build");
		vi.spyOn(build.calls, "watch").mockRejectedValueOnce(UNREACHED).mockRejectedValueOnce(UNREACHED);
		build.status.mockResolvedValueOnce(build.says).mockImplementation(() =>
			new Promise((resolve) => setTimeout(() => resolve(build.says), 8_000)));
		const { made } = list({ build });
		made.setSources(sources("build"));
		const states: string[] = [];
		made.subscribe(() => states.push(made.getState().sources[0].state));
		const stop = made.watch();
		await vi.advanceTimersByTimeAsync(19_000);
		expect(build.status).toHaveBeenCalledTimes(3);
		expect(made.getState().sources[0].state).toBe("ready");
		expect(states).not.toContain("unreachable");
		stop();
	});

	it("does not use an earlier status answer while the next check is silent", async () => {
		const build = backend("build");
		build.calls.watch = vi.fn().mockRejectedValueOnce(UNREACHED).mockImplementationOnce(() =>
			new Promise((_, reject) => setTimeout(() => reject(UNREACHED), 7_000)));
		build.status.mockResolvedValueOnce(build.says).mockResolvedValueOnce(build.says)
			.mockImplementationOnce(() => new Promise((resolve) => setTimeout(() => resolve(build.says), 20_000)));
		const { made } = list({ build });
		made.setSources(sources("build"));
		const stop = made.watch();
		await vi.advanceTimersByTimeAsync(10_001);
		expect(build.status).toHaveBeenCalledTimes(3);
		expect(made.getState().sources[0].state).toBe("waiting");
		await vi.advanceTimersByTimeAsync(7_998);
		expect(made.getState().sources[0].state).toBe("waiting");
		await vi.advanceTimersByTimeAsync(1);
		expect(made.getState().sources[0].state).toBe("unreachable");
		await vi.advanceTimersByTimeAsync(10_000);
		expect(made.getState().sources[0].state).toBe("waiting");
		stop();
	});

	it("caps a slow backend's pauses at 30 seconds and refreshes the open conversation", async () => {
		const build = backend("build", [{ conversation: "a", atMs: 1 }]);
		const { made } = list({ build });
		made.setSources(sources("build"));
		const stop = made.watch();
		await settle();
		const workspace = made.workspaceOf("build")!;
		const shown = vi.fn();
		const close = workspace.client.watch(workspace.organization, shown);
		const { watch } = build.calls;
		const retries: number[] = [];
		build.calls.watch = (_cursor, limit) => {
			retries.push(Date.now() - NOW);
			if (retries.length < 8) return Promise.reject(UNREACHED);
			build.calls.watch = watch;
			return watch(undefined, limit);
		};
		build.down = true;
		build.status.mockResolvedValue(build.says);
		await build.tell();
		build.down = false;
		await vi.advanceTimersByTimeAsync(91_000);
		expect(made.getState().sources[0].state).toBe("busy");
		build.rows[0].seq = 2;
		await vi.advanceTimersByTimeAsync(30_000);
		expect(retries).toEqual([1, 3, 7, 15, 31, 61, 91, 121].map((seconds) => seconds * 1_000));
		expect(made.getState().rows[0].newest.seq).toBe(2);
		expect(shown).toHaveBeenCalledTimes(2);
		expect(made.getState().sources[0].state).toBe("ready");
		close();
		stop();
	});

	it.each(["local", "build"])("never calls %s slow while its status also goes unanswered", async (profile) => {
		const host = backend(profile);
		const { made } = list({ [profile]: host });
		made.setSources(sources(profile));
		const stop = made.watch();
		await settle();
		const states: string[] = [];
		made.subscribe(() => states.push(made.getState().sources[0].state));
		host.status.mockImplementationOnce(() => new Promise((resolve) =>
			setTimeout(() => resolve({ says: "unreachable" }), 20_000)));
		host.down = true;
		await host.tell();
		await vi.advanceTimersByTimeAsync(10_001);
		expect(made.getState().sources[0].state).toBe("unreachable");
		expect(host.status).toHaveBeenCalledTimes(2);
		await vi.advanceTimersByTimeAsync(9_999);
		expect(states).not.toContain("busy");
		host.down = false;
		await vi.advanceTimersByTimeAsync(1_000);
		expect(made.getState().sources[0].state).toBe("ready");
		stop();
	});

	it("resumes the watch immediately when Retry joins a check after a missed watch", async () => {
		const build = backend("build");
		const watch = vi.spyOn(build.calls, "watch").mockRejectedValueOnce(UNREACHED);
		let answer!: (status: WorkspaceStatus) => void;
		build.status.mockResolvedValueOnce(build.says).mockImplementationOnce(() =>
			new Promise((resolve) => { answer = resolve; }));
		const { made } = list({ build });
		made.setSources(sources("build"));
		const stop = made.watch();
		await vi.advanceTimersByTimeAsync(10_001);
		expect(made.getState().sources[0].state).toBe("unreachable");
		made.again("build");
		expect(made.getState().sources[0].state).toBe("reading");
		answer(build.says);
		await settle();
		expect(build.status).toHaveBeenCalledTimes(2);
		// The failed watch, the new gap, then a held watch from its cursor.
		expect(watch.mock.calls.map(([cursor]) => cursor)).toEqual([undefined, undefined, "k1"]);
		expect(made.getState().sources[0].state).toBe("ready");
		stop();
	});

	it("clears the warning on Retry even during an automatic check without a second request", async () => {
		const build = backend("build");
		build.down = true;
		const { made } = list({ build });
		made.setSources(sources("build"));
		const stop = made.watch();
		await settle();
		let answer!: (status: WorkspaceStatus) => void;
		build.status.mockImplementationOnce(() => new Promise((resolve) => { answer = resolve; }));
		await vi.advanceTimersByTimeAsync(1_000);
		expect(made.getState().sources[0].state).toBe("unreachable");
		made.again("build");
		expect(made.getState().sources[0].state).toBe("reading");
		expect(build.status).toHaveBeenCalledTimes(2);
		build.down = false;
		answer(build.says);
		await settle();
		expect(made.getState().sources[0].state).toBe("ready");
		stop();
	});

	it("posts the first message once even if a status poll started before the open", async () => {
		const build = backend("build");
		let finish!: (status: WorkspaceStatus) => void;
		build.status.mockImplementationOnce(() => new Promise((resolve) => { finish = resolve; }));
		build.open.mockResolvedValue({ conversation: "new", principal: "prn-new" });
		const post = vi.spyOn(build.calls, "command");
		const { made } = list({ build });
		made.setSources(sources("build"));
		const stop = made.watch();
		const sent = writeFirst(made, { profile: "build", agentId: "agent-1" }, "Hello", "original");
		await settle();
		expect(build.status).toHaveBeenCalledOnce();
		finish({ says: "empty" });
		expect(await sent).toEqual({ taken: true });
		expect(build.status).toHaveBeenCalledTimes(2);
		expect(post).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ body: "Hello", clientId: "original" }));
		stop();
	});

	it.each(["local", "build"])("retries a missed recent read on %s after the page advanced, even without more events", async (profile) => {
		const host = backend(profile, [{ conversation: "a", atMs: 1 }]);
		const { made } = list({ [profile]: host });
		made.setSources(sources(profile));
		const stop = made.watch();
		await settle();
		const client = made.workspaceOf(profile)!;
		const shown = vi.fn();
		const close = client.client.watch(client.organization, shown);
		await settle();
		const states: string[] = [];
		made.subscribe(() => states.push(made.getState().sources[0].state));
		host.calls.query = vi.fn(host.calls.query).mockRejectedValueOnce(UNREACHED);
		await host.tell();
		expect(states).not.toContain("unreachable");
		expect(made.getState().rows[0].newest.seq).toBe(1);
		host.rows[0].seq = 3;
		await vi.advanceTimersByTimeAsync(1_000);
		await host.tell(false, true);
		expect(made.getState().sources[0].state).toBe("ready");
		expect(made.getState().rows[0].newest.seq).toBe(3);
		expect(shown).toHaveBeenLastCalledWith({ gap: true, events: [] });
		expect(shown).toHaveBeenCalledTimes(3);
		close();
		stop();
	});

	it.each(["local", "build"])(
		"checks status after a watch fails on %s and resumes automatically when the backend returns",
		async (profile) => {
			const host = backend(profile);
			host.calls.watch = vi.fn(host.calls.watch).mockImplementationOnce(async () => {
				host.down = true;
				throw UNREACHED;
			});
			const { made } = list({ [profile]: host });
			made.setSources(sources(profile));
			const stop = made.watch();
			await settle();
			expect(host.status).toHaveBeenCalledTimes(2);
			expect(made.getState().sources[0].state).toBe("unreachable");
			host.down = false;
			await vi.advanceTimersByTimeAsync(1_000);
			expect(made.getState().sources[0].state).toBe("ready");
			stop();
		},
	);

	it("are one list over this computer and the servers, newest first, each with where it is", async () => {
		const here = backend("local", [{ conversation: "a", atMs: 10, unread: 1 }, { conversation: "b", atMs: 30 }]);
		const build = backend("build", [{ conversation: "c", atMs: 20, unread: 2, asking: 1 }]);
		const { made } = list({ local: here, build });
		made.setSources(sources("local", "build"));
		const stop = made.watch();
		await settle();
		const { rows, unread, asking } = made.getState();
		expect(rows.map((row) => [row.conversation, row.source.profile, row.source.server])).toEqual([
			["b", "local", undefined],
			["c", "build", "build-name"],
			["a", "local", undefined],
		]);
		expect({ unread, asking }).toEqual({ unread: 3, asking: 1 });
		expect(made.getState().sources.map(({ profile, state }) => [profile, state])).toEqual([
			["local", "ready"],
			["build", "ready"],
		]);
		stop();
	});

	it("keep two backends' conversations apart when both name them alike", async () => {
		const here = backend("local", [{ conversation: "same", atMs: 1 }]);
		const build = backend("build", [{ conversation: "same", atMs: 2 }]);
		const { made } = list({ local: here, build });
		made.setSources(sources("local", "build"));
		const stop = made.watch();
		await settle();
		const keys = made.getState().rows.map((row) => row.key);
		expect(new Set(keys).size).toBe(2);
		stop();
	});

	it("show the rest while one server can't be reached, and that one's again once it can", async () => {
		const here = backend("local", [{ conversation: "a", atMs: 10 }]);
		const build = backend("build", [{ conversation: "c", atMs: 20 }]);
		build.down = true;
		const { made } = list({ local: here, build });
		made.setSources(sources("local", "build"));
		const stop = made.watch();
		await settle();
		expect(made.getState().rows.map((row) => row.conversation)).toEqual(["a"]);
		expect(made.getState().sources.map(({ state }) => state)).toEqual(["ready", "unreachable"]);
		build.down = false;
		await vi.advanceTimersByTimeAsync(1_000);
		expect(made.getState().rows.map((row) => row.conversation)).toEqual(["c", "a"]);
		expect(made.getState().sources.map(({ state }) => state)).toEqual(["ready", "ready"]);
		stop();
	});

	it("stay in sight, and say so, when the connection to their server ends", async () => {
		const build = backend("build", [{ conversation: "c", atMs: 20 }]);
		const { made } = list({ build });
		made.setSources(sources("build"));
		const stop = made.watch();
		await settle();
		build.down = true;
		await build.tell();
		expect(made.getState().sources[0].state).toBe("unreachable");
		expect(made.getState().rows).toHaveLength(1);
		build.down = false;
		build.rows = [{ conversation: "d", atMs: 40 }, ...build.rows];
		await vi.advanceTimersByTimeAsync(1_000);
		await build.tell();
		expect(made.getState().sources[0].state).toBe("ready");
		expect(made.getState().rows.map((row) => row.conversation)).toEqual(["d", "c"]);
		stop();
	});

	it("are asked for at once when the person tries again, not after the pause their server is in", async () => {
		const build = backend("build", [{ conversation: "c", atMs: 20 }]);
		build.down = true;
		const { made } = list({ build });
		made.setSources(sources("build"));
		const stop = made.watch();
		await settle();
		expect(made.getState().sources[0].state).toBe("unreachable");
		const asked = build.status.mock.calls.length;
		build.down = false;
		made.again("build");
		// It is read meanwhile, and says so.
		expect(made.getState().sources[0].state).toBe("reading");
		await vi.advanceTimersByTimeAsync(10);
		expect(build.status).toHaveBeenCalledTimes(asked + 1);
		expect(made.getState()).toMatchObject({ rows: { length: 1 }, sources: [{ state: "ready" }] });
		// One that was read is left alone.
		made.again();
		await vi.advanceTimersByTimeAsync(10);
		expect(build.status).toHaveBeenCalledTimes(asked + 1);
		expect(made.getState().sources[0].state).toBe("ready");
		stop();
	});

	it("of a server are listed for the view of one from what a server is asked, and again once the list holds more", async () => {
		const build = backend(
			"build",
			Array.from({ length: 60 }, (_, at) => ({ conversation: `c${at}`, atMs: 1_000 - at })),
		);
		const { made } = list({ build });
		made.setSources(sources("build"));
		const stop = made.watch();
		await settle();
		const there = made.workspaceOf("build");
		if (!there) throw new Error("the server's workspace was not reached");
		const listed = async () => {
			const answer = await there.client.query(there.organization, { read: "conversations", limit: 100 });
			return "answer" in answer && answer.answer === "conversations" ? answer.items.length : answer;
		};
		expect(await listed()).toBe(50);
		const heard = vi.fn();
		const unwatch = there.client.watch(there.organization, heard);
		await settle();
		heard.mockClear();
		await made.more();
		// The view is told to read again, and lists each one the list holds.
		expect(heard).toHaveBeenCalledWith({ gap: true, events: [] });
		expect(await listed()).toBe(60);
		expect(build.queries.every(({ read }) => read === "recent")).toBe(true);
		unwatch();
		stop();
	});

	it("ask a server that does not keep them yet for nothing but whether it does, less and less often", async () => {
		const build = backend("build");
		build.says = { says: "old" };
		const { made } = list({ build });
		made.setSources(sources("build"));
		const stop = made.watch();
		await settle();
		expect(made.getState().sources[0].state).toBe("old");
		await vi.advanceTimersByTimeAsync(60 * 60_000);
		// Doubling from 1 s up to 5 min: 9 tries on the way, then 12 an hour.
		expect(build.status.mock.calls.length).toBeLessThan(22);
		expect(build.held).toBe(0);
		expect(build.queries).toEqual([]);
		build.says = { says: "open", workspace: { organization: "org-build", person: "prn-me-build" }, files: false };
		await vi.advanceTimersByTimeAsync(5 * 60_000);
		expect(made.getState().sources[0].state).toBe("ready");
		stop();
	});

	it("are read again each time a backend tells of something new, and watched on only after that", async () => {
		const build = backend("build", [{ conversation: "c", atMs: 20 }]);
		const { made } = list({ build });
		made.setSources(sources("build"));
		const stop = made.watch();
		await settle();
		expect(build.queries).toHaveLength(1);
		build.rows = [{ conversation: "d", atMs: 50, unread: 1 }, ...build.rows];
		await build.tell();
		expect(made.getState().rows.map((row) => row.conversation)).toEqual(["d", "c"]);
		expect(build.queries).toHaveLength(2);
		// The connection is the read's own until it is answered.
		const { query } = build.calls;
		let answer = () => {};
		build.calls.query = async (asked) => {
			await new Promise<void>((resolve) => {
				answer = resolve;
			});
			return query(asked);
		};
		build.rows = [{ conversation: "e", atMs: 60 }, ...build.rows];
		await build.tell();
		const { held } = build;
		await vi.advanceTimersByTimeAsync(10_000);
		expect(build.held).toBe(held);
		answer();
		await vi.advanceTimersByTimeAsync(1_000);
		expect(made.getState().rows.map((row) => row.conversation)).toEqual(["e", "d", "c"]);
		expect(build.held).toBe(held + 1);
		stop();
	});

	it("clears a retained conversation read on another screen after it left the first page", async () => {
		const oldest = { conversation: "old", atMs: 1, unread: 1 };
		const others = Array.from({ length: 49 }, (_, i) => ({ conversation: `c${i}`, atMs: i + 2 }));
		const build = backend("build", [oldest, ...others]);
		const { made } = list({ build });
		made.setSources(sources("build"));
		const stop = made.watch();
		await settle();
		build.rows.unshift({ conversation: "new", atMs: 100 });
		await build.tell();
		expect(made.getState().unread).toBe(1);
		oldest.unread = 0;
		await build.tell(true);
		expect(made.getState().unread).toBe(0);
		stop();
	});

	describe.each([["that finds one conversation", true], ["from before it could", undefined]] as const)("on a backend %s", (_, directWith) => {
		/** 50 on the newest page, and three older ones: one asks. Then `last`
		 * more, of which the list read what fits on its second page. */
		const asked = async (last = 0) => {
			const old: Row = { conversation: "old", atMs: 120, asking: 1 };
			const build = backend("build", [
				...Array.from({ length: 50 }, (_, i) => ({ conversation: `new-${i}`, atMs: 1_000 - i })),
				{ conversation: "before", atMs: 130 },
				old,
				{ conversation: "after", atMs: 110 },
				...Array.from({ length: last }, (_, i) => ({ conversation: `last-${i}`, atMs: 100 - i })),
			]);
			build.says = { ...build.says, directWith } as WorkspaceStatus;
			const { made } = list({ build });
			made.setSources(sources("build"));
			const stop = made.watch();
			await settle();
			await made.more();
			expect(made.getState()).toMatchObject({ asking: 1, rows: { length: Math.min(53 + last, 100) } });
			build.queries.length = 0;
			const shown = () => made.getState().rows.find((row) => row.conversation === "old");
			return { build, made, stop, old, shown };
		};
		/** The rows beyond the newest page. */
		const older = (made: Awaited<ReturnType<typeof asked>>["made"]) =>
			made.getState().rows.slice(50).map((row) => row.conversation);
		const check = directWith
			? { read: "direct_with", agentId: "agent-old" }
			: { read: "recent", kinds: ["dm"], after: { atMs: 951, conversation: "new-49" }, limit: 50 };
		const newestPage = { read: "recent", kinds: ["dm"], limit: 50 };

		it("closes an older conversation's question with one request, and keeps the other older ones", async () => {
			const { build, made, stop, old, shown } = await asked();
			old.asking = 0;
			await build.tell(false, false, [told("edited", "old")]);
			expect(shown()?.asking ?? 0).toBe(0);
			expect(made.getState().asking).toBe(0);
			expect(older(made)).toEqual(["before", "old", "after"]);
			expect(build.queries).toEqual([newestPage, check]);
			stop();
		});

		it.each([told("deleted", "old"), { event: "purged", conversation: "old", through: 1 }])("checks an older row after $event", async (event) => {
			const { build, made, stop, old } = await asked();
			old.asking = 0;
			await build.tell(false, false, [event]);
			expect(made.getState().asking).toBe(0);
			expect(build.queries).toEqual([newestPage, check]);
			stop();
		});

		it("checks an open question again after a gap", async () => {
			const { build, made, stop, old, shown } = await asked();
			old.asking = 0;
			await build.tell(true);
			expect(shown()).toBeDefined();
			expect(made.getState().asking).toBe(0);
			expect(build.queries).toEqual([newestPage, check]);
			stop();
		});

		it("asks nothing more where no older row changed, and once for a row told of twice", async () => {
			const { build, made, stop } = await asked();
			const before = made.getState().rows;
			for (const event of [
				told("edited", "new-3"),
				told("edited", "not-listed"),
				told("posted", "new-3"),
				{ event: "members" },
				{ event: "reacted", conversation: "old", seq: 1, reactions: [] },
				{ event: "entered", conversation: "old", principal: "prn-old" },
				{ event: "left", conversation: "old", principal: "prn-old" },
				{ event: "conversation", id: "old", kind: "dm", visibility: "private", createdAtMs: 1, lastSeq: 1 },
				{ event: "later", conversation: "old" },
			]) {
				build.queries.length = 0;
				await build.tell(false, false, [event]);
				expect(build.queries, event.event).toEqual([newestPage]);
			}
			build.queries.length = 0;
			await build.tell(false, false, [told("edited", "old"), told("edited", "old")]);
			expect(build.queries).toEqual([newestPage, check]);
			expect(made.getState().rows).toEqual(before);
			stop();
		});

		it("asks once for a conversation that a new message moved to the top", async () => {
			const { build, made, stop, old } = await asked();
			Object.assign(old, { asking: 0, atMs: 2_000, seq: 2 });
			await build.tell(false, false, [told("edited", "old"), told("posted", "old")]);
			expect(made.getState().rows[0]).toMatchObject({ conversation: "old", newest: { seq: 2 } });
			expect(made.getState().rows).toHaveLength(53);
			expect(build.queries).toEqual([newestPage]);
			stop();
		});

		it("checks a row whose change is told while another read runs", async () => {
			const { build, made, stop, old } = await asked(60);
			const { query } = build.calls;
			let answer = () => {};
			build.calls.query = async (request) => {
				const page = await query(request);
				await new Promise<void>((resolve) => { answer = resolve; });
				return page;
			};
			const reading = made.more();
			await settle();
			build.calls.query = query;
			old.asking = 0;
			await build.tell(false, false, [told("edited", "old")]);
			expect(made.getState().asking).toBe(1);
			answer();
			await reading;
			await settle();
			expect(made.getState()).toMatchObject({ asking: 0, more: false, rows: { length: 113 } });
			stop();
		});

		it("checks again after a failed check, also a row that waits for nothing", async () => {
			const { build, made, stop, old, shown } = await asked();
			old.asking = 0;
			await build.tell(false, false, [told("edited", "old")]);
			const { query } = build.calls;
			let failed = 0;
			build.calls.query = (request) => {
				const { read, after } = request as { read: string; after?: unknown };
				if (failed > 0 || (read !== "direct_with" && !after)) return query(request);
				failed += 1;
				return Promise.reject(UNREACHED);
			};
			old.text = "changed";
			await build.tell(false, false, [told("edited", "old")]);
			expect(failed).toBe(1);
			expect(shown()?.newest.text).toBe("hi");
			expect(made.getState().rows).toHaveLength(53);
			await vi.advanceTimersByTimeAsync(2_000);
			expect(made.getState().sources[0].state).toBe("ready");
			expect(shown()?.newest.text).toBe("changed");
			// Told of nothing new, it is not checked again.
			build.queries.length = 0;
			await build.tell();
			expect(build.queries).toEqual([newestPage]);
			stop();
		});

		it("checks a question again after its check failed", async () => {
			const { build, made, stop, old } = await asked();
			const { query } = build.calls;
			build.calls.query = vi.fn(query).mockImplementationOnce(query).mockRejectedValueOnce(UNREACHED);
			old.asking = 0;
			await build.tell(false, false, [told("edited", "old")]);
			expect(made.getState().asking).toBe(1);
			await vi.advanceTimersByTimeAsync(2_000);
			expect(made.getState()).toMatchObject({ asking: 0, sources: [{ state: "ready" }] });
			stop();
		});

		it("takes a check that finds nothing as after a gap, and keeps the other older rows", async () => {
			const { build, made, stop } = await asked();
			build.rows = build.rows.filter((row) => row.conversation !== "old");
			await build.tell(false, false, [told("edited", "old")]);
			expect(older(made)).toEqual(directWith ? ["before", "after"] : ["before", "old", "after"]);
			stop();
		});
	});

	it("refresh a withdrawal, a resend and its receipt after a newer conversation pushes the row past page one", async () => {
		const mine = { conversation: "mine", atMs: 1, mine: true, messagesWithdrawn: false, messagesReceived: false, messagesUnconfirmed: false };
		const others = Array.from({ length: 49 }, (_, i) => ({ conversation: `c${i}`, atMs: i + 2 }));
		const build = backend("build", [...others, mine]);
		const { made } = list({ build });
		made.setSources(sources("build"));
		const stop = made.watch();
		await settle();
		build.rows.unshift({ conversation: "new", atMs: 100 });
		await build.tell();
		expect(made.getState().rows[50]?.conversation).toBe("mine");
		expect(build.queries).toHaveLength(2);
		mine.messagesWithdrawn = true;
		await build.tell(true);
		expect(made.getState().rows[50]?.messagesWithdrawn).toBe(true);
		// The resend's hand-over ends with nobody knowing whether it arrived (#4301).
		mine.messagesWithdrawn = false;
		mine.messagesUnconfirmed = true;
		await build.tell(true);
		expect(made.getState().rows[50]?.messagesWithdrawn).toBeUndefined();
		expect(made.getState().rows[50]?.messagesReceived).toBeUndefined();
		expect(made.getState().rows[50]?.messagesUnconfirmed).toBe(true);
		mine.messagesUnconfirmed = false;
		mine.messagesReceived = true;
		await build.tell(true);
		expect(made.getState().rows[50]?.messagesReceived).toBe(true);
		expect(made.getState().rows[50]?.messagesUnconfirmed).toBeUndefined();
		stop();
	});

	it("leave none out when more changed at once than a page holds", async () => {
		const named = (name: string, count: number, from: number) =>
			Array.from({ length: count }, (_, at) => ({ conversation: `${name}${at}`, atMs: from - at }));
		const build = backend("build", named("c", 60, 1_000));
		const { made } = list({ build });
		made.setSources(sources("build"));
		const stop = made.watch();
		await settle();
		await made.more();
		expect(made.getState()).toMatchObject({ more: false, rows: { length: 60 } });
		build.rows = [...named("n", 70, 2_000), ...build.rows];
		await build.tell(true);
		expect(made.getState()).toMatchObject({ more: true, rows: { length: 50 } });
		await made.more();
		await made.more();
		const names = made.getState().rows.map((row) => row.conversation);
		expect(names).toEqual([...named("n", 70, 0), ...named("c", 60, 0)].map(({ conversation }) => conversation));
		expect(made.getState().more).toBe(false);
		stop();
	});

	it("are asked for at a pace of its own from a server that answers every watch at once", async () => {
		const build = backend("build", [{ conversation: "c", atMs: 20 }]);
		let cursor = 0;
		build.calls.watch = vi.fn(async () => ({
			answer: { answer: "watched", with: { gap: cursor === 0, events: [], cursor: `k${++cursor}` } },
		}));
		const { made } = list({ build });
		made.setSources(sources("build"));
		const stop = made.watch();
		await vi.advanceTimersByTimeAsync(60_000);
		expect(vi.mocked(build.calls.watch).mock.calls.length).toBeLessThanOrEqual(62);
		expect(build.queries).toHaveLength(1);
		stop();
	});

	it("take a server that has nothing from its agents yet as read, and find its first message later", async () => {
		const build = backend("build", [{ conversation: "a", atMs: 100 }]);
		const open = build.says;
		build.says = { says: "empty" };
		const { made } = list({ build });
		made.setSources(sources("build"));
		const stop = made.watch();
		await settle();
		expect(made.getState()).toMatchObject({ rows: [], sources: [{ state: "ready" }] });
		// Asking more of it would make the workspace there.
		expect(build.queries).toEqual([]);
		await vi.advanceTimersByTimeAsync(60 * 60_000);
		build.says = open;
		await vi.advanceTimersByTimeAsync(30_000);
		expect(made.getState().rows.map((row) => row.conversation)).toEqual(["a"]);
		stop();
	});

	it("of a server without any for a long time are asked for soon again after it was away", async () => {
		const build = backend("build", [{ conversation: "a", atMs: 100 }]);
		const open = build.says;
		build.says = { says: "empty" };
		const { made } = list({ build });
		made.setSources(sources("build"));
		const stop = made.watch();
		await vi.advanceTimersByTimeAsync(60 * 60_000);
		// No more often than one whose watch is held.
		expect(build.status.mock.calls.length).toBeLessThanOrEqual(361);
		build.down = true;
		await vi.advanceTimersByTimeAsync(10_000);
		expect(made.getState().sources[0].state).toBe("unreachable");
		build.down = false;
		build.says = open;
		await vi.advanceTimersByTimeAsync(10_000);
		expect(made.getState().rows.map((row) => row.conversation)).toEqual(["a"]);
		stop();
	});

	it("stay in sight when their server's clock runs ahead and they fill more than a page", async () => {
		const ahead = NOW + 3_600_000;
		const build = backend(
			"build",
			Array.from({ length: 60 }, (_, at) => ({ conversation: `c${at}`, atMs: ahead - at })),
		);
		build.shownBy = NOW;
		const { made } = list({ build });
		made.setSources(sources("build"));
		const stop = made.watch();
		await settle();
		expect(made.getState().rows).toHaveLength(50);
		await made.more();
		expect(made.getState().rows).toHaveLength(60);
		stop();
	});

	it("of one backend are in sight whatever another still has to read", async () => {
		const here = backend("local", [{ conversation: "old", atMs: 1, unread: 1 }]);
		const build = backend(
			"build",
			Array.from({ length: 60 }, (_, at) => ({ conversation: `c${at}`, atMs: 1_000 - at })),
		);
		// A page this build can show nothing of, with more after it.
		const odd = backend(
			"odd",
			Array.from({ length: 60 }, (_, at) => ({ conversation: `o${at}`, atMs: 2_000 - at, kind: "from_later" })),
		);
		const { made } = list({ local: here, build, odd });
		made.setSources(sources("local", "build", "odd"));
		const stop = made.watch();
		await settle();
		const { rows, unread, more } = made.getState();
		expect({ rows: rows.length, unread, more }).toEqual({ rows: 51, unread: 1, more: true });
		expect(rows[50].conversation).toBe("old");
		stop();
	});

	it("shares one older page between two open columns without paging a different backend", async () => {
		const rows = Array.from({ length: 120 }, (_, i) => ({ conversation: `dm-${i}`, atMs: 1_000 - i }));
		const local = backend("local", rows);
		const server = backend("build", rows);
		const { made } = list({ local, build: server });
		made.setSources(sources("local", "build"));
		const stop = made.watch();
		await settle();
		await Promise.all([made.more("local"), made.more("local")]);
		expect(local.queries).toHaveLength(2);
		expect(server.queries).toHaveLength(1);
		expect(made.getState().sources.map(({ next }) => next?.conversation)).toEqual(["dm-99", "dm-49"]);
		await made.more("local");
		expect(made.getState().sources.map(({ next }) => next?.conversation)).toEqual([undefined, "dm-49"]);
		expect(local.open).not.toHaveBeenCalled();
		expect(server.open).not.toHaveBeenCalled();
		stop();
	});

	it("are no more than a list holds, whatever a server goes on naming", async () => {
		const named = (from: number, count: number) =>
			Array.from({ length: count }, (_, at) => ({ conversation: `c${from + at}`, atMs: from + at }));
		const build = backend("build", named(0, 1_100));
		const { made } = list({ build });
		made.setSources(sources("build"));
		const stop = made.watch();
		await settle();
		for (let page = 1; page < 25; page += 1) await made.more();
		expect(made.getState().rows).toHaveLength(1_000);
		expect(made.getState().more).toBe(false);
		// The newest are still told, and the oldest make room.
		build.rows = [...build.rows, ...named(1_100, 30)];
		await build.tell();
		const { rows } = made.getState();
		expect(rows).toHaveLength(1_000);
		expect(rows[0].conversation).toBe("c1129");
		stop();
	});

	it("begin with an agent on a server that had none, whose workspace is there at once", async () => {
		const build = backend("build");
		const open = build.says;
		build.says = { says: "empty" };
		build.open.mockImplementation(async () => {
			build.says = open;
			return { conversation: "new", principal: "prn-new" };
		});
		const { made } = list({ build });
		made.setSources(sources("build"));
		const stop = made.watch();
		await settle();
		expect(made.workspaceOf("build")).toBeUndefined();
		expect(await made.openWith("build", "agent-1")).toEqual({ conversation: "new", principal: "prn-new" });
		expect(build.open).toHaveBeenCalledWith("build", "agent-1");
		expect(made.workspaceOf("build")).toMatchObject({ organization: "org-build", person: "prn-me-build" });
		// The try that was waiting for its turn is not made beside it.
		await vi.advanceTimersByTimeAsync(5 * 60_000);
		expect(build.status).toHaveBeenCalledTimes(2);
		stop();
	});

	it("can be begun while no list shows, and nothing is watched for it", async () => {
		const build = backend("build");
		build.open.mockResolvedValue({ conversation: "new", principal: "prn-new" });
		const { made } = list({ build });
		made.setSources(sources("build"));
		await made.openWith("build", "agent-1");
		expect(made.workspaceOf("build")).toMatchObject({ organization: "org-build" });
		await settle();
		expect(build.held).toBe(0);
	});

	it("say why one could not be begun, and ask that server nothing more for it", async () => {
		const build = backend("build");
		const refused = { refused: { reason: "hosting.server_agent_unknown" } };
		build.open.mockResolvedValue(refused);
		const { made } = list({ build });
		made.setSources(sources("build"));
		expect(await made.openWith("build", "agent-1")).toEqual(refused);
		expect(build.status).not.toHaveBeenCalled();
	});

	it("wait no longer once the person read one here, also while its backend still says unread", async () => {
		const here = backend("local", [
			{ conversation: "a", atMs: 200, seq: 3, unread: 2 },
			{ conversation: "b", atMs: 100, seq: 1, unread: 1 },
		]);
		const { made } = list({ local: here });
		made.setSources(sources("local"));
		const stop = made.watch();
		await settle();
		const unread = () => made.getState().rows.map((row) => [row.conversation, row.unread]);
		expect(unread()).toEqual([["a", 2], ["b", 1]]);
		made.heardReadMark("local", "a", 3);
		expect(unread()).toEqual([["a", 0], ["b", 1]]);
		expect(made.getState().unread).toBe(1);
		// Read again before the backend was told: what was read here stands.
		await here.tell();
		expect(unread()).toEqual([["a", 0], ["b", 1]]);
		// A newer message waits again.
		here.rows = [
			{ conversation: "a", atMs: 300, seq: 4, unread: 3 },
			{ conversation: "b", atMs: 100, seq: 1, unread: 1 },
		];
		await here.tell();
		expect(unread()).toEqual([["a", 3], ["b", 1]]);
		// One that arrives in the conversation the person has open: read there
		// after the list read it, and read again before its backend was told.
		made.heardReadMark("local", "a", 4);
		expect(unread()).toEqual([["a", 0], ["b", 1]]);
		await here.tell();
		expect(unread()).toEqual([["a", 0], ["b", 1]]);
		expect(made.getState().rows.map((row) => row.conversation)).toEqual(["a", "b"]);
		stop();
	});

	it("converge on one message time after reading a server 300 ms ahead at different moments", async () => {
		const real = NOW + 300;
		const early = backend("early", [{ conversation: "same", atMs: real }]);
		const late = backend("late", early.rows);
		early.shownBy = NOW;
		const { made } = list({ early, late });
		made.setSources(sources("early"));
		const stop = made.watch();
		await settle();
		const times = () => made.getState().rows.map((row) => row.newest.atMs);
		expect(times()).toEqual([NOW]);
		vi.setSystemTime(NOW + 500);
		late.shownBy = Date.now();
		made.setSources(sources("early", "late"));
		await settle();
		expect(times()).toEqual([real, NOW]);
		vi.setSystemTime(real + 60_001);
		early.shownBy = Date.now();
		await early.tell();
		expect(times()).toEqual([real, real]);
		stop();
	});

	it("keep aging a message still capped at each read for more than a day", async () => {
		const build = backend("build", [{ conversation: "ahead", atMs: NOW + 3 * 86_400_000 }]);
		build.shownBy = NOW;
		const { made } = list({ build });
		made.setSources(sources("build"));
		const stop = made.watch();
		await settle();
		vi.setSystemTime(NOW + 86_400_000);
		build.shownBy = Date.now();
		await build.tell();
		expect(made.getState().rows[0].newest.atMs).toBe(NOW);
		stop();
	});

	it("keep the time a message was first seen with when its server's clock runs ahead", async () => {
		// Such a server's times are cut to now, so each read says a later one.
		vi.setSystemTime(100);
		const build = backend("build", [{ conversation: "ahead", atMs: 100 }]);
		const here = backend("local", [{ conversation: "a", atMs: 150 }]);
		const { made } = list({ local: here, build });
		made.setSources(sources("local", "build"));
		const stop = made.watch();
		await settle();
		vi.setSystemTime(200);
		build.rows = [{ conversation: "ahead", atMs: 200 }];
		await build.tell();
		const seen = () => made.getState().rows.map((row) => [row.conversation, row.newest.atMs]);
		expect(seen()).toEqual([["a", 150], ["ahead", 100]]);
		// Another message has a time of its own.
		build.rows = [{ conversation: "ahead", atMs: 300, seq: 2 }];
		await build.tell();
		expect(seen()).toEqual([["ahead", 300], ["a", 150]]);
		stop();
	});

	it("hold one watch for each server however many lists show, and none while none does", async () => {
		const build = backend("build", [{ conversation: "c", atMs: 20 }]);
		const { made } = list({ build });
		made.setSources(sources("build"));
		await vi.advanceTimersByTimeAsync(60_000);
		expect(build.status).not.toHaveBeenCalled();
		const stops = [made.watch(), made.watch()];
		await settle();
		// The first answers at once with a gap, the second is held.
		expect(build.held).toBe(2);
		stops[0]();
		stops[0]();
		await build.tell();
		await vi.advanceTimersByTimeAsync(1_000);
		expect(build.held).toBe(3);
		stops[1]();
		await build.tell();
		await vi.advanceTimersByTimeAsync(60 * 60_000);
		expect(build.held).toBe(3);
		// What was read stays in sight for the next time.
		expect(made.getState().rows).toHaveLength(1);
	});

	it("hold the same watch on a server as the conversation open beside them", async () => {
		const build = backend("build", [{ conversation: "c", atMs: 20 }]);
		const { made } = list({ build });
		made.setSources(sources("build"));
		const stopList = made.watch();
		await settle();
		expect(build.held).toBe(2);
		const there = made.workspaceOf("build");
		const open: unknown[] = [];
		const stopOpen = there?.client.watch("org-build", (watched) => open.push(watched));
		await settle();
		// It reads what is there now, and asks the server for no watch of its own.
		expect(open).toEqual([{ gap: true, events: [] }]);
		expect(build.held).toBe(2);
		await build.tell();
		expect(open).toHaveLength(2);
		await vi.advanceTimersByTimeAsync(1_000);
		expect(build.held).toBe(3);
		// The list going leaves the conversation its watch.
		stopList();
		await build.tell();
		expect(open).toHaveLength(3);
		await vi.advanceTimersByTimeAsync(1_000);
		expect(build.held).toBe(4);
		stopOpen?.();
		await build.tell();
		await vi.advanceTimersByTimeAsync(60 * 60_000);
		expect(build.held).toBe(4);
	});

	it("leave a conversation open beside them no watch while nobody sees the window", async () => {
		const build = backend("build", [{ conversation: "c", atMs: 20 }]);
		let seen = true;
		const told = new Set<() => void>();
		const see = async (now: boolean) => {
			seen = now;
			for (const listener of told) listener();
			await settle();
		};
		const visibility = {
			visible: () => seen,
			onChange: (listener: () => void) => {
				told.add(listener);
				return () => told.delete(listener);
			},
		};
		const { made } = list({ build }, { visibility });
		made.setSources(sources("build"));
		const stopList = made.watch();
		await settle();
		const open: unknown[] = [];
		const stopOpen = made.workspaceOf("build")?.client.watch("org-build", (watched) => open.push(watched));
		await settle();
		await see(false);
		await build.tell();
		const held = build.held;
		await vi.advanceTimersByTimeAsync(60 * 60_000);
		expect(build.held).toBe(held);
		await see(true);
		expect(build.held).toBe(held + 1);
		stopOpen?.();
		stopList();
		expect(told.size).toBe(0);
	});

	it("ask nothing while nobody sees the window, also of a server that is away", async () => {
		const here = backend("local", [{ conversation: "a", atMs: 10 }]);
		const build = backend("build", [{ conversation: "c", atMs: 20 }]);
		build.down = true;
		let seen = false;
		const told = new Set<() => void>();
		const see = async (now: boolean) => {
			seen = now;
			for (const listener of told) listener();
			await settle();
		};
		const { made } = list(
			{ local: here, build },
			{
				visibility: {
					visible: () => seen,
					onChange: (listener) => {
						told.add(listener);
						return () => told.delete(listener);
					},
				},
			},
		);
		made.setSources(sources("local", "build"));
		const stop = made.watch();
		await vi.advanceTimersByTimeAsync(60 * 60_000);
		expect(here.status).not.toHaveBeenCalled();
		await see(true);
		expect(made.getState().rows).toHaveLength(1);
		await see(false);
		const asked = { status: build.status.mock.calls.length, held: here.held };
		await here.tell();
		await vi.advanceTimersByTimeAsync(60 * 60_000);
		expect({ status: build.status.mock.calls.length, held: here.held }).toEqual(asked);
		build.down = false;
		here.rows = [];
		await see(true);
		expect(made.getState().rows.map((row) => row.conversation)).toEqual(["c"]);
		stop();
		expect(told.size).toBe(0);
	});

	it("keeps watching while hidden when a background watcher holds it, and stops once released", async () => {
		const here = backend("local", [{ conversation: "a", atMs: 10, unread: 1 }]);
		const seen = false;
		const told = new Set<() => void>();
		const { made } = list(
			{ local: here },
			{
				visibility: {
					visible: () => seen,
					onChange: (listener) => {
						told.add(listener);
						return () => told.delete(listener);
					},
				},
			},
		);
		made.setSources(sources("local"));
		const stopVisible = made.watch();
		await settle();
		expect(here.status).not.toHaveBeenCalled();
		expect(made.readProgress("local")).toEqual({ started: 0, completed: 0 });

		// A pending kept desktop alert holds a background watch even while hidden.
		const stopBg = made.watch({ background: true });
		await settle();
		expect(made.getState().rows).toHaveLength(1);
		expect(made.getState().rows[0].unread).toBe(1);
		expect(made.readProgress("local")).toEqual({ started: 1, completed: 1 });

		// Local heardReadMark does not advance backend readProgress.
		made.heardReadMark("local", "a", 1);
		expect(made.readProgress("local")).toEqual({ started: 1, completed: 1 });

		// A read on another device wakes the watch and updates rows while still hidden.
		here.rows = [{ conversation: "a", atMs: 10, unread: 0 }];
		await here.tell();
		await settle();
		expect(made.getState().rows[0].unread).toBe(0);
		expect(made.readProgress("local")).toEqual({ started: 2, completed: 2 });

		// Releasing the background watch stops polling while hidden.
		stopBg();
		const held = here.held;
		await here.tell();
		await vi.advanceTimersByTimeAsync(60 * 60_000);
		expect(here.held).toBe(held);

		stopVisible();
		expect(told.size).toBe(0);
	});

	it("say where an answer did not go out", async () => {
		const build = backend("build", [{ conversation: "c", atMs: 20 }, { conversation: "d", atMs: 10 }]);
		const { made, keepers } = list({ build });
		const post = { clientId: "c-1", body: "B, please.", after: 0, atMs: NOW };
		keepers.get("build")?.put({ ...post, conversation: "c", notSent: { reason: "not_confirmed" } });
		// One that is only on its way is not told of.
		keepers.get("build")?.put({ ...post, conversation: "d", clientId: "c-2" });
		made.setSources(sources("build"));
		const stop = made.watch();
		await vi.waitFor(() => expect(made.getState().rows).toHaveLength(2));
		expect(made.getState().rows.map((row) => [row.conversation, row.notSent])).toEqual([
			["c", true],
			["d", false],
		]);
		keepers.get("build")?.drop("c-1");
		expect(made.getState().rows.every((row) => !row.notSent)).toBe(true);
		stop();
	});

	it("tell of an answer that did not go out also where its conversation is not in the list", async () => {
		const build = backend("build", [{ conversation: "c", atMs: 20 }]);
		build.down = true;
		const { made, keepers } = list({ build });
		const post = { clientId: "c-1", body: "B, please.", after: 0, atMs: 1, notSent: { reason: "not_confirmed" } };
		keepers.get("build")?.put({ ...post, conversation: "c" });
		keepers.get("build")?.put({ ...post, conversation: "gone", clientId: "c-2" });
		made.setSources(sources("build"));
		const stop = made.watch();
		await settle();
		const told = () => made.getState().sources[0].notSent.map(({ clientId }) => clientId);
		expect(told()).toEqual(["c-1", "c-2"]);
		build.down = false;
		await vi.advanceTimersByTimeAsync(1_000);
		expect(made.getState().rows[0].notSent).toBe(true);
		expect(told()).toEqual(["c-2"]);
		keepers.get("build")?.drop("c-2");
		expect(told()).toEqual([]);
		stop();
	});

	it("stop telling of an answer once it is kept no more, whoever let go of it", async () => {
		const build = backend("build", [{ conversation: "c", atMs: 20 }]);
		const { made, keepers, hearing } = list({ build });
		const post = { clientId: "c-1", body: "B, please.", after: 0, atMs: 1, notSent: { reason: "not_confirmed" } };
		keepers.get("build")?.put({ ...post, conversation: "c" });
		made.setSources(sources("build"));
		const stop = made.watch();
		await settle();
		expect(made.getState().rows[0].notSent).toBe(true);
		keepers.get("build")?.drop("c-1");
		expect(made.getState().rows[0].notSent).toBe(false);
		stop();
		expect(hearing.size).toBe(0);
		// What became of one meanwhile is told when the list shows again.
		keepers.get("build")?.put({ ...post, conversation: "c" });
		const again = made.watch();
		expect(made.getState().rows[0].notSent).toBe(true);
		again();
	});

	it("are asked for less and less often from a server that answers and then breaks every watch", async () => {
		const build = backend("build", [{ conversation: "c", atMs: 20 }]);
		const { watch } = build.calls;
		build.calls.watch = (cursor, limit) => (cursor === undefined ? watch(cursor, limit) : Promise.reject(UNREACHED));
		const { made } = list({ build });
		made.setSources(sources("build"));
		const stop = made.watch();
		await vi.advanceTimersByTimeAsync(10 * 60_000);
		// A responsive status keeps retries at 30 seconds after the first five pauses.
		expect(build.status).toHaveBeenCalledTimes(25);
		// Once a watch held, the next break is a first one.
		build.calls.watch = watch;
		await vi.advanceTimersByTimeAsync(5 * 60_000);
		expect(made.getState().sources[0].state).toBe("ready");
		await vi.advanceTimersByTimeAsync(60_000);
		const asked = build.status.mock.calls.length;
		build.down = true;
		await build.tell();
		// The failed watch is checked immediately, then retried after a second.
		expect(build.status).toHaveBeenCalledTimes(asked + 1);
		build.down = false;
		await vi.advanceTimersByTimeAsync(1_000);
		expect(build.status).toHaveBeenCalledTimes(asked + 2);
		expect(made.getState().sources[0].state).toBe("ready");
		stop();
	});

	it("are asked for again soon from a server whose watches last until their deadline", async () => {
		const build = backend("build", [{ conversation: "c", atMs: 20 }]);
		const { watch } = build.calls;
		build.calls.watch = (cursor, limit) =>
			cursor === undefined
				? watch(cursor, limit)
				: new Promise((_, reject) => setTimeout(() => reject(UNREACHED), 10_000));
		const { made } = list({ build });
		made.setSources(sources("build"));
		const stop = made.watch();
		await vi.advanceTimersByTimeAsync(60 * 60_000);
		// Ten seconds of watching, and one until the next try.
		expect(build.status.mock.calls.length).toBeGreaterThan(300);
		stop();
	});

	it("take files once their backend does, with the client they have", async () => {
		const build = backend("build", [{ conversation: "c", atMs: 20 }]);
		const { made } = list({ build });
		made.setSources(sources("build"));
		const stop = made.watch();
		await settle();
		const client = made.workspaceOf("build")?.client;
		expect(made.workspaceOf("build")?.files).toBeUndefined();
		// It was updated, and is there again.
		build.says = { ...build.says, files: true } as WorkspaceStatus;
		build.down = true;
		await build.tell();
		build.down = false;
		await vi.advanceTimersByTimeAsync(2_000);
		const files = made.workspaceOf("build")?.files;
		expect(await files?.read({ conversation: "c", seq: 1 }, { id: "att-1", name: "plan.md", mediaType: "text/markdown", bytes: 9, sha256: "ab" })).toMatchObject({ refused: { reason: "denied" } });
		expect(made.workspaceOf("build")?.client).toBe(client);
		stop();
	});

	it("keep what the person decided once their backend does, the same lists while it still does (#2846)", async () => {
		const build = backend("build", [{ conversation: "c", atMs: 20 }]);
		const { made } = list({ build });
		made.setSources(sources("build"));
		const stop = made.watch();
		await settle();
		expect(made.workspaceOf("build")?.decisions).toBeUndefined();
		// It goes away and is there again, read anew each time.
		const comesBack = async (says: WorkspaceStatus) => {
			build.says = says;
			build.down = true;
			await build.tell();
			build.down = false;
			const asked = build.status.mock.calls.length;
			await vi.advanceTimersByTimeAsync(60_000);
			expect(build.status.mock.calls.length).toBeGreaterThan(asked);
		};
		const open = build.says;
		await comesBack({ ...open, decisions: true } as WorkspaceStatus);
		const decisions = made.workspaceOf("build")?.decisions;
		expect(decisions).toBeDefined();
		await comesBack({ ...open, decisions: true } as WorkspaceStatus);
		expect(made.workspaceOf("build")?.decisions).toBe(decisions);
		// One that no longer keeps them offers none.
		await comesBack(open);
		expect(made.workspaceOf("build")?.decisions).toBeUndefined();
		stop();
	});

	it("go with their server once its connection is removed", async () => {
		const here = backend("local", [{ conversation: "a", atMs: 10 }]);
		const build = backend("build", [{ conversation: "c", atMs: 20, unread: 4 }]);
		const { made } = list({ local: here, build });
		made.setSources(sources("local", "build"));
		const stop = made.watch();
		await settle();
		made.setSources(sources("local"));
		expect(made.getState().rows.map((row) => row.conversation)).toEqual(["a"]);
		expect(made.getState().unread).toBe(0);
		const { held } = build;
		await build.tell();
		expect(build.held).toBe(held);
		stop();
	});

	it("keep a server's connection when only its name changes", async () => {
		const build = backend("build", [{ conversation: "c", atMs: 20 }]);
		const { made } = list({ build });
		made.setSources(sources("build"));
		const stop = made.watch();
		await settle();
		made.setSources([{ profile: "build", server: "renamed" }]);
		expect(made.getState().rows[0].source.server).toBe("renamed");
		await settle();
		expect(build.status).toHaveBeenCalledTimes(1);
		stop();
	});

	it("tell of each server whose conversations were shown, and of none that had none", async () => {
		const build = backend("build", [{ conversation: "c", atMs: 20 }]);
		const { made, shown } = list({ local: backend("local", [{ conversation: "a", atMs: 1 }]), build, quiet: backend("quiet") });
		made.setSources(sources("local", "build", "quiet"));
		const stop = made.watch();
		await settle();
		expect(shown.mock.calls).toEqual([["build"]]);
		stop();
	});

	it("come in pages: more are read from each backend that has more, and stay when the newest are read again", async () => {
		const many = Array.from({ length: 70 }, (_, at) => ({ conversation: `c${at}`, atMs: 1_000 - at }));
		const build = backend("build", many);
		const { made } = list({ local: backend("local", [{ conversation: "a", atMs: 5 }]), build });
		made.setSources(sources("local", "build"));
		const stop = made.watch();
		await settle();
		expect(made.getState().rows).toHaveLength(51);
		expect(made.getState().more).toBe(true);
		await made.more();
		expect(made.getState().rows).toHaveLength(71);
		expect(made.getState().more).toBe(false);
		build.rows = [{ conversation: "new", atMs: 2_000 }, ...many.filter((row) => row.conversation !== "c3")];
		await build.tell();
		const { rows } = made.getState();
		expect(rows[0].conversation).toBe("new");
		expect(rows.some((row) => row.conversation === "c3")).toBe(false);
		expect(rows).toHaveLength(71);
		stop();
	});

	it("uses Work's recent list for people even when there are no conversations", async () => {
		const build = backend("build");
		const { made } = list({ build });
		made.setSources(sources("build"));
		const stop = made.watch();
		await settle();
		const before = [...build.queries];
		const people = await made.workspaceOf("build")?.client.query("org-build", { read: "people" });
		expect(people).toMatchObject({ answer: "people", people: [{ id: "prn-me-build" }] });
		expect(build.queries).toEqual(before);
		stop();
	});

	it("give the client of a conversation's backend, the same one while its workspace is", async () => {
		const build = backend("build", [{ conversation: "c", atMs: 20 }]);
		const { made } = list({ build });
		made.setSources(sources("build"));
		expect(made.workspaceOf("build")).toBeUndefined();
		const stop = made.watch();
		await settle();
		const first = made.workspaceOf("build");
		expect(first).toMatchObject({ organization: "org-build", person: "prn-me-build" });
		const people = await first?.client.query("org-build", { read: "people" });
		expect(people).toMatchObject({ answer: "people", people: [{ id: "prn-me-build" }, { id: "prn-c", name: "c" }] });
		build.down = true;
		await build.tell();
		expect(made.workspaceOf("build")?.client).toBe(first?.client);
		stop();
	});

	it("forget what was read when a server's workspace is another one than before", async () => {
		const build = backend("build", [{ conversation: "c", atMs: 20 }]);
		const { made } = list({ build });
		made.setSources(sources("build"));
		made.watch()();
		await settle();
		const stop = made.watch();
		await settle();
		build.says = { says: "open", workspace: { organization: "org-new", person: "prn-new" }, files: false };
		// More than a page: what is older than it would stay in sight otherwise.
		build.rows = Array.from({ length: 60 }, (_, at) => ({ conversation: `n${at}`, atMs: 1_000 - at }));
		stop();
		const again = made.watch();
		await settle();
		expect(made.workspaceOf("build")?.organization).toBe("org-new");
		await made.more();
		const names = made.getState().rows.map((row) => row.conversation);
		expect(names).toHaveLength(60);
		expect(names).not.toContain("c");
		again();
	});

	it("take nothing a former workspace of the server still answers", async () => {
		const build = backend(
			"build",
			Array.from({ length: 60 }, (_, at) => ({ conversation: `c${at}`, atMs: 1_000 - at })),
		);
		const { made } = list({ build });
		made.setSources(sources("build"));
		const stop = made.watch();
		await settle();
		const { query } = build.calls;
		const late: (() => void)[] = [];
		build.calls.query = async (asked) => {
			const answered = await query(asked);
			if ((asked as { after?: unknown }).after) await new Promise<void>((resolve) => late.push(resolve));
			return answered;
		};
		const older = made.more();
		await settle();
		build.down = true;
		await build.tell();
		build.down = false;
		build.says = { says: "open", workspace: { organization: "org-new", person: "prn-new" }, files: false };
		build.rows = [{ conversation: "n", atMs: 5_000 }];
		await vi.advanceTimersByTimeAsync(1_000);
		const seen = new Set<string>();
		made.subscribe(() => {
			for (const row of made.getState().rows) seen.add(row.conversation);
		});
		for (const answer of late) answer();
		await older;
		await settle();
		expect([...seen]).toEqual(["n"]);
		expect(made.getState()).toMatchObject({ sources: [{ state: "ready" }], more: false });
		expect(made.getState().rows.map((row) => row.conversation)).toEqual(["n"]);
		stop();
	});

	describe("searching what was said (#3270)", () => {
		const searching = (name: string, rows: Row[]) => {
			const there = backend(name, rows);
			there.says = { ...there.says, search: true } as WorkspaceStatus;
			return there;
		};
		const search = async (made: ReturnType<typeof list>["made"], profile: string) => {
			const answer = made.search(profile, "said");
			await settle();
			return answer;
		};

		it("finds what was said with agents, and says why a computer was not searched", async () => {
			const build = searching("build", [{ conversation: "a", atMs: NOW }]);
			build.hits = [{ conversation: "a", atMs: NOW - 100 }];
			const old = backend("old", [{ conversation: "c", atMs: NOW }]);
			const away = backend("away");
			away.down = true;
			const { made } = list({ build, old, away });
			made.setSources(sources("build", "old", "away"));
			made.watch();
			await settle();
			const found = await search(made, "build");
			expect(found).toMatchObject({ hits: [{ conversation: "a", body: "said in a" }], more: false });
			expect(found).not.toHaveProperty("part");
			expect(build.queries[build.queries.length - 1]).toEqual({ read: "search", text: "said", kinds: ["dm"], limit: 50 });
			expect(await search(made, "away")).toBe("unreachable");
			// One from before search is not asked what it can't answer.
			expect(await search(made, "old")).toBe("old");
			expect(old.queries.some(({ read }) => read === "search")).toBe(false);
			expect([made.searches("build"), made.searches("old"), made.searches("away")]).toEqual([true, false, false]);
		});

		it("lists the conversation of an old message, so that it opens", async () => {
			const rows = Array.from({ length: 120 }, (_, index) => ({ conversation: `c${index}`, atMs: NOW - index }));
			const local = searching("local", rows);
			local.hits = [{ conversation: "c110", atMs: NOW - 110 }];
			const { made } = list({ local });
			made.setSources(sources("local"));
			made.watch();
			await settle();
			expect(made.getState().rows).toHaveLength(50);
			expect(await search(made, "local")).toMatchObject({ hits: [{ conversation: "c110" }] });
			expect(made.getState().rows.some(({ key }) => key === "local c110")).toBe(true);
		});

		it("asks nothing of a computer in a short break", async () => {
			const build = searching("build", [{ conversation: "a", atMs: NOW }]);
			const { made } = list({ build });
			made.setSources(sources("build"));
			made.watch();
			await settle();
			let answer = (_: WorkspaceStatus) => {};
			build.status.mockImplementationOnce(() => new Promise((resolve) => (answer = resolve)));
			build.down = true;
			await build.tell();
			expect(made.getState().sources[0].state).toBe("waiting");
			expect(made.searches("build")).toBe(false);
			expect(await search(made, "build")).toBe("reading");
			answer({ says: "unreachable" });
			await settle();
			expect(await search(made, "build")).toBe("unreachable");
		});

		it("says when not every conversation was searched, and not when only the list could not be read on", async () => {
			const rows = Array.from({ length: 60 }, (_, index) => ({ conversation: `c${index}`, atMs: NOW - index }));
			const local = searching("local", rows);
			local.complete = false;
			const { made } = list({ local });
			made.setSources(sources("local"));
			made.watch();
			await settle();
			expect(await search(made, "local")).toEqual({ hits: [], more: false, part: true });
			local.complete = true;
			local.hits = [{ conversation: "gone", atMs: NOW }];
			expect(await search(made, "local")).not.toHaveProperty("part");
		});
	});
});
