import { afterEach, describe, expect, it, vi } from "vitest";
import {
	type KnownAgent,
	type PersonalCalls,
	type PersonalClientOptions,
	createPersonalTeamClient,
} from "@/lib/team/client/personalTeamClient";
import { createTeamClientStore } from "@/lib/team/client/teamClientStore";

const WORKSPACE = { organization: "org-mine", person: "prn-me" };

/** A message as the core writes it. */
const message = (seq: number, author: string, body = "hello") => ({
	id: `msg-${seq}`,
	conversation: "cnv-ops",
	seq,
	author,
	body,
	mentions: [],
	clientId: `c-${seq}`,
	createdAtMs: 1_000 + seq,
});

const recent = (parties: unknown[], next?: { atMs: number; conversation: string }) => ({
	schemaVersion: 1,
	answer: {
		answer: "recent",
		with: {
			items: parties.map((party, index) => ({
				conversation: `cnv-${index}`,
				kind: "dm",
				with: [party],
				newest: { seq: 1, atMs: 5, author: "prn-me" },
			})),
			next,
		},
	},
});

function calls(overrides: Partial<PersonalCalls> = {}): PersonalCalls {
	return {
		query: vi.fn(async () => ({ schemaVersion: 1, answer: { answer: "granted", with: [] } })),
		command: vi.fn(async () => ({ schemaVersion: 1, reply: { reply: "done" } })),
		watch: vi.fn(() => new Promise<unknown>(() => {})),
		...overrides,
	};
}

function client(given: PersonalCalls, known: KnownAgent[] = [], extra: Partial<PersonalClientOptions> = {}) {
	return createPersonalTeamClient(WORKSPACE, given, { known: () => known, personName: "You", ...extra });
}

afterEach(() => {
	vi.useRealTimers();
});

describe("the personal workspace's client", () => {
	it("lists the one workspace, as the person's own and founded by them", async () => {
		const [joined, ...more] = await client(calls()).workspaces();
		expect(more).toEqual([]);
		expect(joined).toMatchObject({ id: "org-mine", principal: "prn-me", personal: true, founded: true, manages: true });
	});

	it("lists the newest conversations by who is in them, leaving out a kind it does not know", async () => {
		const row = {
			conversation: "cnv-0b",
			kind: "dm",
			with: [{ principal: "prn-c3", kind: "agent", agentId: "agent-login", name: "login-fix", here: true }],
			newest: { seq: 9, atMs: 1_797_763_200_000, author: "prn-c3", text: "Two ways to fix it.", files: 1 },
			unread: 2,
			lastReadSeq: 7,
		};
		const next = { atMs: 1_797_763_200_000, conversation: "cnv-0b" };
		const given = calls({
			query: vi.fn(async () => ({
				schemaVersion: 1,
				answer: {
					answer: "recent",
					with: {
						organizationId: "org-mine",
						kinds: ["dm"],
						items: [row, { ...row, conversation: "cnv-room", kind: "room" }, { ...row, newest: undefined }],
						next,
					},
				},
			})),
		});
		const asked = { read: "recent", kinds: ["dm"], limit: 50 } as const;
		expect(await client(given).query("org-mine", asked)).toEqual({ answer: "recent", items: [row], next });
		expect(given.query).toHaveBeenCalledWith(asked);
	});

	it("uses the principals Work already read without asking the backend again", async () => {
		const given = calls();
		const known = [{ id: "agent-a", name: "login-fix", principal: "prn-a" }];
		const read = await client(given, known).query("org-mine", { read: "people" });
		if (!("answer" in read) || read.answer !== "people") throw new Error("Missing people");
		expect(read.people.map((each) => each.id)).toEqual(["prn-me", "prn-a"]);
		expect(given.query).not.toHaveBeenCalled();
	});

	it("counts the open questions of a conversation, and reads what a message asks and answers", async () => {
		const ask = {
			response: { kind: "masked" },
			state: "answered",
			settledBy: 2,
			settledAtMs: 1_500,
			otherwise: "Start fresh",
			byMs: 9_000,
		};
		const answers = { seq: 1, value: { kind: "select", optionIds: ["o2"] } };
		const row = {
			conversation: "cnv-1",
			kind: "dm",
			with: [],
			newest: { seq: 2, atMs: 5, author: "prn-me", text: "Start fresh", files: 0 },
			unread: 0,
			lastReadSeq: 2,
			asking: 3,
		};
		const given = calls({
			query: vi.fn(async (query: unknown) => ({
				schemaVersion: 1,
				answer:
					(query as { read: string }).read === "recent"
						? { answer: "recent", with: { items: [row] } }
						: {
								answer: "messages",
								with: {
									messages: [
										{ ...message(1, "prn-agent"), ask },
										{ ...message(2, "prn-me"), answers },
										{ ...message(3, "prn-agent"), ask: { state: "paused" }, answers: { value: 1 } },
									],
									more: false,
								},
							},
			})),
		});
		const list = await client(given).query("org-mine", { read: "recent", kinds: ["dm"], limit: 50 });
		expect(list).toEqual({ answer: "recent", items: [row] });
		const read = await client(given).query("org-mine", {
			read: "timeline",
			conversation: "cnv-1",
			range: "latest",
			limit: 50,
		});
		if (!("answer" in read) || read.answer !== "messages") throw new Error(`no messages: ${JSON.stringify(read)}`);
		// A form or a state this build has no word for is read as unknown: never
		// as a card it would draw half of, nor as a settled question.
		expect(read.messages.map((each) => [each.ask, each.answers])).toEqual([
			[{ ...ask, response: { kind: "unknown" } }, undefined],
			[undefined, answers],
			[{ state: "unknown" }, undefined],
		]);
	});

	it("keeps someone in a conversation it can't name an agent by", async () => {
		const given = calls({
			query: vi.fn(async () => ({
				schemaVersion: 1,
				answer: {
					answer: "recent",
					with: {
						items: [
							{
								conversation: "cnv-1",
								kind: "dm",
								with: [{ principal: "prn-c3", kind: "robot" }],
								newest: { seq: 1, atMs: 5, author: "prn-c3", text: "" },
							},
						],
					},
				},
			})),
		});
		const read = await client(given).query("org-mine", { read: "recent", kinds: ["dm"], limit: 50 });
		if (!("answer" in read) || read.answer !== "recent") throw new Error(`no list: ${JSON.stringify(read)}`);
		expect(read.items).toEqual([
			{
				conversation: "cnv-1",
				kind: "dm",
				with: [{ principal: "prn-c3", kind: "unknown" }],
				newest: { seq: 1, atMs: 5, author: "prn-c3", text: "", files: 0 },
				unread: 0,
				lastReadSeq: 0,
			},
		]);
	});

	it("shows the person's messages as their own and the rest as agents', since nobody signs there", async () => {
		const given = calls({
			query: vi.fn(async () => ({
				schemaVersion: 1,
				answer: { answer: "messages", with: { messages: [message(1, "prn-me"), message(2, "prn-agent")], more: false } },
			})),
		});
		const asked = { read: "messages", conversation: "cnv-ops", range: "latest", limit: 50 } as const;
		const read = await client(given).query("org-mine", asked);
		expect(given.query).toHaveBeenCalledWith(asked);
		if (!("answer" in read) || read.answer !== "messages") throw new Error(`not messages: ${JSON.stringify(read)}`);
		expect(read.messages.map((each) => [each.seq, each.shownAs])).toEqual([
			[1, "local"],
			[2, "agent"],
		]);
	});

	it("names recent DM agents by their app names, backend names or IDs, without asking for a roster", async () => {
		const agents = vi.fn();
		const given = {
			...calls(),
			agents,
			query: vi.fn(async () => recent([
				{ kind: "agent", agentId: "ag-lead", principal: "prn-lead", name: "Old" },
				{ kind: "agent", agentId: "ag-gone", principal: "prn-gone", name: "Scout" },
				{ kind: "agent", agentId: "ag-other", principal: "prn-other" },
				{ kind: "agent", agentId: "ag-odd", principal: "prn-me" },
				{ kind: "person", agentId: "ag-person", principal: "prn-person" },
				{ kind: "agent", agentId: "ag-missing" },
				{ kind: "agent", principal: "prn-missing" },
			])),
		};
		const known: KnownAgent[] = [
			{ id: "ag-lead", name: "Lead", handle: "You", provider: "claude", state: "working" },
			{ id: "ag-odd", name: "Odd" },
		];
		const read = await client(given, known).query("org-mine", { read: "people" });
		expect(agents).not.toHaveBeenCalled();
		if (!("answer" in read) || read.answer !== "people") throw new Error(`not people: ${JSON.stringify(read)}`);
		expect(read.people).toEqual([
			{ kind: "person", id: "prn-me", name: "You", handle: "you", role: "owner" },
			// The same handle gets a number of its own.
			{
				kind: "agent",
				id: "prn-lead",
				name: "Lead",
				handle: "you-2",
				owner: "prn-me",
				agentId: "ag-lead",
				provider: "claude",
				state: "working",
			},
			{ kind: "agent", id: "prn-gone", name: "Scout", handle: "scout", owner: "prn-me", agentId: "ag-gone" },
			{ kind: "agent", id: "prn-other", name: "ag-other", handle: "ag-other", owner: "prn-me", agentId: "ag-other" },
		]);
	});

	it("makes an agent's handle of the words given for it, so a new name leaves its handle", async () => {
		const known: KnownAgent[] = [
			{ id: "ag-lead", name: "Fix the phone login", handle: "claude-resume-2", principal: "prn-lead" },
		];
		const read = await client(calls(), known).query("org-mine", { read: "people" });
		if (!("answer" in read) || read.answer !== "people") throw new Error(`not people: ${JSON.stringify(read)}`);
		expect(read.people[1]).toMatchObject({ name: "Fix the phone login", handle: "claude-resume-2" });
	});

	it("reads DM pages with the negotiated features, merging each agent once and keeping known principals", async () => {
		const next = { atMs: 5, conversation: "cnv-1" };
		const first = { kind: "agent", agentId: "ag-first", principal: "prn-first" };
		const query = vi.fn()
			.mockResolvedValueOnce(recent([first], next))
			.mockResolvedValueOnce(recent([first, { kind: "agent", agentId: "ag-last", principal: "prn-last" }]));
		const known = [{ id: "ag-known", name: "Known", principal: "prn-known" }, { id: "ag-last", name: "Last" }];
		const mine = createPersonalTeamClient({ ...WORKSPACE, reads: ["files"] }, calls({ query }), {
			known: () => known, personName: "You",
		});
		const read = await mine.query("org-mine", { read: "people" });
		const ask = { read: "recent", kinds: ["dm"], limit: 100 };
		expect(query.mock.calls).toEqual([[ask, ["files"]], [{ ...ask, after: next }, ["files"]]]);
		if (!("answer" in read) || read.answer !== "people") throw new Error("Missing people");
		expect(read.people.map((each) => each.name)).toEqual(["You", "Known", "ag-first", "Last"]);
	});

	it("stops at a repeated cursor even when the app knows no agents", async () => {
		const query = vi.fn(async () => recent([{ kind: "agent", agentId: "ag-1", principal: "prn-1" }], {
			atMs: 1, conversation: "cnv-1",
		}));
		const read = await client(calls({ query })).query("org-mine", { read: "people" });
		expect(query).toHaveBeenCalledTimes(2);
		expect(read).toMatchObject({ answer: "people", people: [{ id: "prn-me" }, { id: "prn-1", agentId: "ag-1" }] });
	});

	it("lets the store retry a failed page instead of replacing unread senders with a partial list", async () => {
		const query = vi.fn()
			.mockResolvedValueOnce(recent([{ kind: "agent", agentId: "ag-a", principal: "prn-a" }], { atMs: 1, conversation: "dm" }))
			.mockRejectedValueOnce({ code: "team_unreachable" });
		expect(await client(calls({ query })).query("org-mine", { read: "people" })).toEqual({
			refused: { reason: "unavailable" },
		});
	});

	it.each([null, { refused: { refused: "unsupported" } }])("keeps known people when recent is unavailable: %j", async (answer) => {
		const given = calls({ query: vi.fn(async () => answer) });
		const known = [{ id: "ag-a", principal: "prn-a", name: "A" }, { id: "ag-b", name: "B" }];
		const read = await client(given, known).query("org-mine", { read: "people" });
		expect(read).toMatchObject({ answer: "people", people: [{ id: "prn-me" }, { id: "prn-a" }] });
	});

	it("sends the core's command without what only the view uses", async () => {
		const given = calls({
			command: vi.fn(async () => ({ schemaVersion: 1, reply: { reply: "posted", seq: 3, notDelivered: [] } })),
		});
		const target = { author: "prn-me", clientId: "c-1" };
		const reply = await client(given).command("org-mine", {
			do: "edit",
			conversation: "cnv-ops",
			seq: 1,
			body: "again",
			target,
			thread: 1,
		});
		expect(given.command).toHaveBeenCalledWith({ do: "edit", conversation: "cnv-ops", seq: 1, body: "again" });
		expect(reply).toEqual({ reply: "posted", seq: 3, notDelivered: [] });
	});

	it("tells the host's refusal, the home's, and why the backend wasn't reached, each by its reason", async () => {
		const refusing = (answer: unknown) => client(calls({ command: vi.fn(async () => answer) }));
		const post = { do: "post", conversation: "cnv-ops", body: "hi", mentions: [], clientId: "c-9" } as const;
		expect(await refusing({ schemaVersion: 1, refused: { refused: "not_member" } }).command("org-mine", post)).toEqual(
			{ refused: { reason: "not_member" } },
		);
		expect(await refusing({ schemaVersion: 1, refusedAtHome: "unknown_agent" }).command("org-mine", post)).toEqual({
			refused: { reason: "home.unknown_agent" },
		});
		const off = client(
			calls({
				command: vi.fn(async () => {
					throw { code: "team_hosting_failed", because: "personal_off" };
				}),
			}),
		);
		expect(await off.command("org-mine", post)).toEqual({ refused: { reason: "hosting.personal_off" } });
		expect(await refusing("not an answer").command("org-mine", post)).toEqual({ refused: { reason: "unreadable" } });
	});

	it("holds no other workspace, and nothing a team host has: unsent changes, signing again, take-downs", async () => {
		const given = calls();
		const mine = client(given);
		expect(await mine.query("org-other", { read: "conversations", limit: 10 })).toEqual({ refused: { reason: "unknown_organization" } });
		expect(await mine.command("org-other", { do: "mark_read", conversation: "cnv-ops", seq: 1 })).toEqual({
			refused: { reason: "unknown_organization" },
		});
		expect(given.query).not.toHaveBeenCalled();
		expect(given.command).not.toHaveBeenCalled();
		expect(await mine.unsent("org-mine")).toEqual([]);
		expect(await mine.tryAgain("org-mine", "c-1")).toBeNull();
		for (const refused of [
			await mine.signAgain("org-mine"),
			await mine.tryAllAgain("org-mine", []),
			await mine.takeDown("org-mine", { conversation: "cnv-ops", seq: 1, target: { author: "prn-me", clientId: "c-1" } }),
		])
			expect(refused).toEqual({ refused: { reason: "unsupported" } });
	});

	it("reads its name from the host's hello", async () => {
		const given = calls({
			query: vi.fn(async () => ({
				schemaVersion: 1,
				answer: { answer: "hello", with: { organization: { id: "org-mine", name: "Mine" } } },
			})),
		});
		expect(await client(given).hello("org-mine")).toEqual({ name: "Mine" });
		expect(given.query).toHaveBeenCalledWith({ read: "hello" });
	});
});

describe("the personal workspace's watch", () => {
	const page = (cursor: string, extra: Record<string, unknown> = {}) => ({
		schemaVersion: 1,
		answer: { answer: "watched", with: { gap: false, events: [], cursor, more: false, ...extra } },
	});

	it("asks from now on, then from each cursor, and hands over what came, marked", async () => {
		const pages = [
			page("k1", { gap: true }),
			page("k2", { events: [{ event: "posted", ...message(4, "prn-agent") }] }),
		];
		const asked: (string | undefined)[] = [];
		const watch = vi.fn((cursor: string | undefined) => {
			asked.push(cursor);
			const next = pages.shift();
			return next ? Promise.resolve(next) : new Promise<unknown>(() => {});
		});
		const told: unknown[] = [];
		const stop = client(calls({ watch })).watch("org-mine", (watched) => told.push(watched));
		await vi.waitFor(() => expect(asked).toEqual([undefined, "k1", "k2"]));
		expect(told).toEqual([
			{ gap: true, events: [] },
			{ gap: false, events: [{ event: "posted", message: expect.objectContaining({ seq: 4, shownAs: "agent" }) }] },
		]);
		stop();
	});

	it("waits while the window is not seen, and goes on once it is", async () => {
		let seen = false;
		let again: () => void = () => {};
		const watch = vi.fn(() => new Promise<unknown>(() => {}));
		const stop = client(calls({ watch }), [], {
			visible: () => seen,
			onVisible: (told: () => void) => {
				again = told;
				return () => {};
			},
		}).watch("org-mine", () => {});
		await Promise.resolve();
		expect(watch).not.toHaveBeenCalled();
		seen = true;
		again();
		await vi.waitFor(() => expect(watch).toHaveBeenCalledTimes(1));
		stop();
	});

	it("starts over from now after a refusal, a while later and longer each time", async () => {
		vi.useFakeTimers();
		const asked: (string | undefined)[] = [];
		const answers: unknown[] = [
			page("k1"),
			{ schemaVersion: 1, refused: { refused: "cursor_expired" } },
			{ schemaVersion: 1, refused: { refused: "cursor_expired" } },
		];
		const watch = vi.fn((cursor: string | undefined) => {
			asked.push(cursor);
			return answers.length ? Promise.resolve(answers.shift()) : new Promise<unknown>(() => {});
		});
		const stop = client(calls({ watch }), [], { restartMs: 100, maxRestartMs: 1_000 }).watch("org-mine", () => {});
		await vi.advanceTimersByTimeAsync(0);
		expect(asked).toEqual([undefined, "k1"]);
		await vi.advanceTimersByTimeAsync(99);
		expect(asked).toHaveLength(2);
		await vi.advanceTimersByTimeAsync(1);
		expect(asked).toEqual([undefined, "k1", undefined]);
		// Twice as long the second time.
		await vi.advanceTimersByTimeAsync(199);
		expect(asked).toHaveLength(3);
		await vi.advanceTimersByTimeAsync(1);
		expect(asked).toHaveLength(4);
		stop();
	});

	it("asks again at once after one gap, and a while later, longer each time, while gaps go on", async () => {
		vi.useFakeTimers();
		const asked: (string | undefined)[] = [];
		const answers: unknown[] = [
			page("k1", { gap: true }),
			page("k2", { gap: true }),
			page("k3", { gap: true }),
			page("k4"),
			page("k5", { gap: true }),
			page("k6", { gap: true }),
		];
		const watch = vi.fn((cursor: string | undefined) => {
			asked.push(cursor);
			return answers.length ? Promise.resolve(answers.shift()) : new Promise<unknown>(() => {});
		});
		const told: unknown[] = [];
		const stop = client(calls({ watch }), [], { restartMs: 100, maxRestartMs: 1_000 }).watch("org-mine", (watched) =>
			told.push(watched),
		);
		// The first gap is a watch beginning: asked again at once.
		await vi.advanceTimersByTimeAsync(0);
		expect(asked).toEqual([undefined, "k1"]);
		// Another gap: a while later.
		await vi.advanceTimersByTimeAsync(99);
		expect(asked).toHaveLength(2);
		await vi.advanceTimersByTimeAsync(1);
		expect(asked).toEqual([undefined, "k1", "k2"]);
		// And twice as long the time after.
		await vi.advanceTimersByTimeAsync(199);
		expect(asked).toHaveLength(3);
		await vi.advanceTimersByTimeAsync(1);
		// A page that is no gap is followed at once, and a single gap after
		// it is too.
		expect(asked).toEqual([undefined, "k1", "k2", "k3", "k4", "k5"]);
		// The page that was no gap made the wait short again.
		await vi.advanceTimersByTimeAsync(99);
		expect(asked).toHaveLength(6);
		await vi.advanceTimersByTimeAsync(1);
		expect(asked).toEqual([undefined, "k1", "k2", "k3", "k4", "k5", "k6"]);
		// Each gap was told: the store reads again.
		expect(told).toHaveLength(5);
		stop();
	});

	it("takes the gap that starts a watch over after a refusal as a first one", async () => {
		vi.useFakeTimers();
		const asked: (string | undefined)[] = [];
		const answers: unknown[] = [
			page("k1", { gap: true }),
			{ schemaVersion: 1, refused: { refused: "cursor_expired" } },
			page("k2", { gap: true }),
		];
		const watch = vi.fn((cursor: string | undefined) => {
			asked.push(cursor);
			return answers.length ? Promise.resolve(answers.shift()) : new Promise<unknown>(() => {});
		});
		const stop = client(calls({ watch }), [], { restartMs: 100, maxRestartMs: 1_000 }).watch("org-mine", () => {});
		await vi.advanceTimersByTimeAsync(0);
		expect(asked).toEqual([undefined, "k1"]);
		// The refusal waits; the gap that starts over from now does not.
		await vi.advanceTimersByTimeAsync(100);
		expect(asked).toEqual([undefined, "k1", undefined, "k2"]);
		stop();
	});

	it("asks no more often than its pace, whatever a host answers at once, and at once after a wait", async () => {
		vi.useFakeTimers();
		let cursor = 0;
		const watch = vi.fn(async () => {
			cursor += 1;
			return cursor === 1 ? page("k1", { gap: true }) : page(`k${cursor}`);
		});
		const stop = client(calls({ watch }), [], { paceMs: 1_000 }).watch("org-mine", () => {});
		await vi.advanceTimersByTimeAsync(0);
		// The gap that begins it is followed at once.
		expect(watch).toHaveBeenCalledTimes(2);
		await vi.advanceTimersByTimeAsync(10_000);
		expect(watch).toHaveBeenCalledTimes(12);
		watch.mockImplementation(async () => {
			await new Promise((resolve) => setTimeout(resolve, 6_000));
			return page(`k${++cursor}`);
		});
		await vi.advanceTimersByTimeAsync(1_000);
		expect(watch).toHaveBeenCalledTimes(13);
		await vi.advanceTimersByTimeAsync(6_000);
		expect(watch).toHaveBeenCalledTimes(14);
		stop();
		await vi.advanceTimersByTimeAsync(60_000);
		expect(watch).toHaveBeenCalledTimes(14);
	});

	it("goes on at once after a window seen again cut a pause short", async () => {
		vi.useFakeTimers();
		let again: () => void = () => {};
		let down = true;
		const watch = vi.fn(async () => {
			if (down) throw { code: "team_unreachable" };
			return watch.mock.calls.length > 5 ? new Promise<unknown>(() => {}) : page("k1", { gap: true });
		});
		const stop = client(calls({ watch }), [], {
			restartMs: 1_000,
			maxRestartMs: 30_000,
			onVisible: (told: () => void) => {
				again = told;
				return () => {};
			},
		}).watch("org-mine", () => {});
		// Failed at 0, 1, 3 and 7 s: the next pause is 8 s.
		await vi.advanceTimersByTimeAsync(7_000);
		expect(watch).toHaveBeenCalledTimes(4);
		down = false;
		again();
		await vi.advanceTimersByTimeAsync(0);
		expect(watch).toHaveBeenCalledTimes(6);
		// And what was left of that pause starts no watch beside it.
		await vi.advanceTimersByTimeAsync(60_000);
		expect(watch).toHaveBeenCalledTimes(6);
		stop();
	});

	it("keeps its pace also when what is done with a page takes longer than that", async () => {
		vi.useFakeTimers();
		let cursor = 0;
		const watch = vi.fn(async () => page(`k${++cursor}`, { events: [{ event: "posted", ...message(cursor, "prn-agent") }] }));
		const stop = client(calls({ watch }), [], { paceMs: 1_000 }).watch(
			"org-mine",
			() => new Promise((resolve) => setTimeout(resolve, 2_000)),
		);
		await vi.advanceTimersByTimeAsync(29_999);
		expect(watch).toHaveBeenCalledTimes(10);
		stop();
	});

	it("is taken up again only once what it told of was taken in", async () => {
		const watch = vi.fn((cursor: string | undefined) =>
			cursor === undefined ? Promise.resolve(page("k1", { gap: true })) : new Promise<unknown>(() => {}),
		);
		let taken = () => {};
		const stop = client(calls({ watch })).watch(
			"org-mine",
			() =>
				new Promise<void>((resolve) => {
					taken = resolve;
				}),
		);
		await new Promise((resolve) => setTimeout(resolve, 0));
		expect(watch).toHaveBeenCalledTimes(1);
		taken();
		await vi.waitFor(() => expect(watch).toHaveBeenCalledTimes(2));
		stop();
	});

	it("tells that the host is away when it refuses a watch from now on, not when a place in it expired", async () => {
		vi.useFakeTimers();
		const refused = { schemaVersion: 1, refused: { refused: "cursor_expired" } };
		const answers: unknown[] = [page("k1"), refused, page("k2")];
		const watch = vi.fn(async () => answers.shift() ?? refused);
		const onAway = vi.fn();
		const stop = client(calls({ watch }), [], { restartMs: 100, onAway }).watch("org-mine", () => {});
		await vi.advanceTimersByTimeAsync(99);
		expect(onAway).not.toHaveBeenCalled();
		await vi.advanceTimersByTimeAsync(1);
		// Its new place expired as well, and then nothing could be watched.
		expect(watch).toHaveBeenCalledTimes(4);
		expect(onAway).not.toHaveBeenCalled();
		await vi.advanceTimersByTimeAsync(200);
		expect(onAway).toHaveBeenCalledTimes(1);
		stop();
	});

	it("watches no other workspace", () => {
		const watch = vi.fn(() => new Promise<unknown>(() => {}));
		client(calls({ watch })).watch("org-other", () => {})();
		expect(watch).not.toHaveBeenCalled();
	});

	/** A backend whose watch answers once it is told to, with `page(cursor)`
	 * and what else it is given. */
	function heldWatch() {
		const asked: (string | undefined)[] = [];
		const waiting: ((answer: unknown) => void)[] = [];
		const watch = vi.fn(
			(cursor: string | undefined) =>
				new Promise<unknown>((resolve) => {
					asked.push(cursor);
					waiting.push(resolve);
				}),
		);
		const answer = (cursor: string, extra: Record<string, unknown> = {}) => waiting.shift()?.(page(cursor, extra));
		return { asked, watch, answer };
	}
	const posted = (seq: number) => ({ events: [{ event: "posted", ...message(seq, "prn-agent") }] });

	it("owes the reader a gap when applying a page failed before a quiet watch", async () => {
		vi.useFakeTimers();
		const logged = vi.spyOn(console, "error").mockImplementation(() => {});
		const backend = heldWatch();
		const take = vi.fn().mockResolvedValueOnce(undefined).mockRejectedValueOnce(new Error("read failed"));
		const stop = client(calls({ watch: backend.watch })).watch("org-mine", take);
		backend.answer("k1", { gap: true });
		await vi.advanceTimersByTimeAsync(0);
		backend.answer("k2", posted(5));
		await vi.advanceTimersByTimeAsync(0);
		backend.answer("k3");
		await vi.advanceTimersByTimeAsync(0);
		logged.mockRestore();
		expect(take).toHaveBeenLastCalledWith({ gap: true, events: [] });
		expect(take).toHaveBeenCalledTimes(3);
		stop();
	});

	it("holds one watch for all who watch the workspace, and tells each what came", async () => {
		const backend = heldWatch();
		const mine = client(calls({ watch: backend.watch }));
		const list: unknown[] = [];
		const open: unknown[] = [];
		const stopList = mine.watch("org-mine", (watched) => list.push(watched));
		const stopOpen = mine.watch("org-mine", (watched) => open.push(watched));
		await vi.waitFor(() => expect(backend.asked).toEqual([undefined]));
		backend.answer("k1", { gap: true });
		await vi.waitFor(() => expect(backend.asked).toEqual([undefined, "k1"]));
		backend.answer("k2", posted(4));
		await vi.waitFor(() => expect(backend.asked).toEqual([undefined, "k1", "k2"]));
		const told = [
			{ gap: true, events: [] },
			{ gap: false, events: [{ event: "posted", message: expect.objectContaining({ seq: 4 }) }] },
		];
		expect(list).toEqual(told);
		expect(open).toEqual(told);
		stopList();
		stopOpen();
	});

	it("tells one that comes once the watch is held a gap of its own at once, and asks nothing more for it", async () => {
		const backend = heldWatch();
		const mine = client(calls({ watch: backend.watch }));
		const stopList = mine.watch("org-mine", () => {});
		await vi.waitFor(() => expect(backend.asked).toHaveLength(1));
		backend.answer("k1", { gap: true });
		await vi.waitFor(() => expect(backend.asked).toEqual([undefined, "k1"]));
		const open: unknown[] = [];
		const stopOpen = mine.watch("org-mine", (watched) => open.push(watched));
		await vi.waitFor(() => expect(open).toEqual([{ gap: true, events: [] }]));
		backend.answer("k2", posted(5));
		await vi.waitFor(() => expect(open).toHaveLength(2));
		expect(open[1]).toEqual({ gap: false, events: [expect.objectContaining({ event: "posted" })] });
		expect(backend.asked).toEqual([undefined, "k1", "k2"]);
		stopList();
		stopOpen();
	});

	it("tells one that comes while the host is away the next page as a gap", async () => {
		vi.useFakeTimers();
		const answers: unknown[] = [page("k1", { gap: true })];
		const watch = vi.fn(async () => {
			const next = answers.shift();
			if (next === undefined) throw { code: "team_unreachable" };
			return next === "held" ? new Promise<unknown>(() => {}) : next;
		});
		const mine = client(calls({ watch }), [], { restartMs: 1_000 });
		const stopList = mine.watch("org-mine", () => {});
		await vi.advanceTimersByTimeAsync(0);
		expect(watch).toHaveBeenCalledTimes(2);
		const open: unknown[] = [];
		const stopOpen = mine.watch("org-mine", (watched) => open.push(watched));
		// It is asked at once for the one that came, and is still away.
		await vi.advanceTimersByTimeAsync(0);
		expect(watch).toHaveBeenCalledTimes(3);
		expect(open).toEqual([]);
		// Back from where it was: what came meanwhile, and a gap for the one
		// that has read nothing yet.
		answers.push(page("k2", posted(6)), "held");
		await vi.advanceTimersByTimeAsync(2_000);
		expect(watch).toHaveBeenCalledTimes(5);
		expect(open).toEqual([{ gap: true, events: [expect.objectContaining({ event: "posted" })] }]);
		stopList();
		stopOpen();
	});

	it("tells nothing more to one that stopped watching while it took in what it was told", async () => {
		const backend = heldWatch();
		const mine = client(calls({ watch: backend.watch }));
		const stopList = mine.watch("org-mine", () => {});
		await vi.waitFor(() => expect(backend.asked).toHaveLength(1));
		backend.answer("k1", { gap: true });
		await vi.waitFor(() => expect(backend.asked).toEqual([undefined, "k1"]));
		let taken = () => {};
		const open = vi.fn(
			() =>
				new Promise<void>((resolve) => {
					taken = resolve;
				}),
		);
		const stopOpen = mine.watch("org-mine", open);
		await vi.waitFor(() => expect(open).toHaveBeenCalledTimes(1));
		backend.answer("k2", posted(7));
		await new Promise((resolve) => setTimeout(resolve, 0));
		stopOpen();
		taken();
		await vi.waitFor(() => expect(backend.asked).toEqual([undefined, "k1", "k2"]));
		expect(open).toHaveBeenCalledTimes(1);
		stopList();
	});

	it("goes on for the others, and for itself, when one fails to take in a page", async () => {
		const said = vi.spyOn(console, "error").mockImplementation(() => {});
		const backend = heldWatch();
		const mine = client(calls({ watch: backend.watch }));
		const list: unknown[] = [];
		let pages = 0;
		const stopList = mine.watch("org-mine", (watched) => list.push(watched));
		const stopOpen = mine.watch("org-mine", () => {
			pages += 1;
			if (pages === 2) throw new Error("taken in badly");
		});
		await vi.waitFor(() => expect(backend.asked).toHaveLength(1));
		backend.answer("k1", { gap: true });
		await vi.waitFor(() => expect(backend.asked).toHaveLength(2));
		backend.answer("k2", posted(8));
		await vi.waitFor(() => expect(backend.asked).toEqual([undefined, "k1", "k2"]));
		backend.answer("k3", posted(9));
		await vi.waitFor(() => expect(backend.asked).toEqual([undefined, "k1", "k2", "k3"]));
		expect(list).toHaveLength(3);
		expect(pages).toBe(3);
		expect(said).toHaveBeenCalledTimes(1);
		said.mockRestore();
		stopList();
		stopOpen();
	});

	it("asks at once for one that comes while it waits to ask again after a failure", async () => {
		vi.useFakeTimers();
		let away = true;
		const asked: number[] = [];
		const watch = vi.fn(async (): Promise<unknown> => {
			asked.push(Date.now());
			if (away) throw { code: "team_unreachable" };
			return asked.length === 2 ? page("k1", { gap: true }) : new Promise<unknown>(() => {});
		});
		const mine = client(calls({ watch }), [], { restartMs: 30_000 });
		const stopOpen = mine.watch("org-mine", () => {});
		await vi.advanceTimersByTimeAsync(0);
		expect(watch).toHaveBeenCalledTimes(1);
		away = false;
		const list: unknown[] = [];
		const stopList = mine.watch("org-mine", (watched) => list.push(watched));
		await vi.advanceTimersByTimeAsync(0);
		// Asked when it came, not 30 s after the failure; the gap is followed
		// at once.
		expect(asked).toEqual([asked[0], asked[0], asked[0]]);
		expect(list).toEqual([{ gap: true, events: [] }]);
		stopOpen();
		stopList();
	});

	it("tells one that comes while nobody sees the window nothing until there is a page", async () => {
		const backend = heldWatch();
		let seen = true;
		const mine = client(calls({ watch: backend.watch }), [], { visible: () => seen });
		const stopList = mine.watch("org-mine", () => {});
		await vi.waitFor(() => expect(backend.asked).toHaveLength(1));
		backend.answer("k1", { gap: true });
		await vi.waitFor(() => expect(backend.asked).toEqual([undefined, "k1"]));
		seen = false;
		const open: unknown[] = [];
		const stopOpen = mine.watch("org-mine", (watched) => open.push(watched));
		await new Promise((resolve) => setTimeout(resolve, 0));
		expect(open).toEqual([]);
		seen = true;
		backend.answer("k2", posted(10));
		await vi.waitFor(() => expect(open).toEqual([{ gap: true, events: [expect.objectContaining({ event: "posted" })] }]));
		stopList();
		stopOpen();
	});

	it("goes on while anyone watches, stops with the last, and starts from now after that", async () => {
		const backend = heldWatch();
		const mine = client(calls({ watch: backend.watch }));
		const stopList = mine.watch("org-mine", () => {});
		const stopOpen = mine.watch("org-mine", () => {});
		await vi.waitFor(() => expect(backend.asked).toHaveLength(1));
		backend.answer("k1", { gap: true });
		await vi.waitFor(() => expect(backend.asked).toEqual([undefined, "k1"]));
		stopOpen();
		backend.answer("k2");
		await vi.waitFor(() => expect(backend.asked).toEqual([undefined, "k1", "k2"]));
		stopList();
		backend.answer("k3");
		await new Promise((resolve) => setTimeout(resolve, 0));
		expect(backend.asked).toEqual([undefined, "k1", "k2"]);
		const again: unknown[] = [];
		const stopAgain = mine.watch("org-mine", (watched) => again.push(watched));
		await vi.waitFor(() => expect(backend.asked).toEqual([undefined, "k1", "k2", undefined]));
		backend.answer("k4", { gap: true });
		await vi.waitFor(() => expect(again).toEqual([{ gap: true, events: [] }]));
		stopAgain();
	});
});

describe("the personal workspace in the client store", () => {
	it("names an agent let in by its first message after the window read who is in (#2958)", async () => {
		let registered = false;
		let second: (page: unknown) => void = () => {};
		const pages: Promise<unknown>[] = [
			Promise.resolve({ schemaVersion: 1, answer: { answer: "watched", with: { gap: true, events: [], cursor: "k1", more: false } } }),
			new Promise((resolve) => {
				second = resolve;
			}),
		];
		const given = calls({
			watch: vi.fn(() => pages.shift() ?? new Promise<unknown>(() => {})),
			// The backend knows it in the workspace only once it wrote.
			query: vi.fn(async () => recent(registered ? [{ kind: "agent", agentId: "ag-scout", principal: "prn-scout" }] : [])),
		});
		const store = createTeamClientStore(client(given, [{ id: "ag-scout", name: "Scout" }]));
		await store.start();
		const people = () => store.getState().workspaces.get("org-mine")?.people;
		await vi.waitFor(() => expect(people()?.has("prn-me")).toBe(true));
		expect(people()?.has("prn-scout")).toBe(false);
		registered = true;
		const said = { event: "posted", ...message(1, "prn-scout", "Done.") };
		second({ schemaVersion: 1, answer: { answer: "watched", with: { gap: false, events: [said], cursor: "k2", more: false } } });
		await vi.waitFor(() => expect(people()?.get("prn-scout")?.name).toBe("Scout"));
		store.stop();
	});
});
