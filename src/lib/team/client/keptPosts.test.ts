import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { TeamWatched } from "@/lib/team/client/contract";
import { type KeptPost, type KeptPosts, RESEND_WITHIN_MS } from "@/lib/team/client/keptPosts";
import { createPersonalTeamClient, type PersonalCalls } from "@/lib/team/client/personalTeamClient";
import { questionPostId } from "@/lib/team/client/questionPost";

const ORG = "org-build";
const ME = "prn-me";
const CNV = "cnv-1";
const NOW = 1_797_760_000_000;
const UNREACHED = { code: "team_unreachable" };
/** Why a post the server did not confirm goes out by itself no more. */
const LATE = { reason: "not_confirmed" };

const POST = { do: "post", conversation: CNV, body: "B, please.", mentions: [], clientId: "c-1" } as const;

/** A keeper in memory, as the app's own is over its storage. */
function keeper(posts: KeptPost[] = []): KeptPosts {
	let held = posts;
	let busy = false;
	const listeners = new Set<() => void>();
	const become = (now: KeptPost[]) => {
		held = now;
		for (const listener of listeners) listener();
	};
	return {
		list: () => held,
		put: (post) => become([...held.filter((each) => each.clientId !== post.clientId), post]),
		drop: (clientId) => become(held.filter((each) => each.clientId !== clientId)),
		onChange: (listener) => {
			listeners.add(listener);
			return () => listeners.delete(listener);
		},
		// As the app's lock, taken only when it is free.
		alone: async (work) => {
			if (busy) return undefined;
			busy = true;
			try {
				return await work();
			} finally {
				busy = false;
			}
		},
	};
}

const kept = (more: Partial<KeptPost> = {}): KeptPost => ({
	conversation: CNV,
	clientId: "c-1",
	body: "B, please.",
	after: 7,
	atMs: NOW,
	...more,
});

/** A server that keeps the posts that reach it, once each. `down`: nothing
 * reaches it. `deaf`: a post arrives and its answer does not. */
function server() {
	const state = { down: false, deaf: false, posted: [] as { seq: number; clientId: string; body: string; author?: string }[] };
	const reach = () => {
		if (state.down) throw UNREACHED;
	};
	const watches: ((page: unknown) => void)[] = [];
	const calls = {
		query: vi.fn(async (query: unknown) => {
			reach();
			const { range, limit } = query as { range: { after: number }; limit: number };
			const later = state.posted.filter((each) => each.seq > range.after);
			const messages = later.slice(0, limit).map((each) => ({
				author: ME,
				...each,
				id: `msg-${each.seq}`,
				conversation: CNV,
				mentions: [],
				createdAtMs: 1,
			}));
			return { answer: { answer: "messages", with: { messages, more: later.length > messages.length } } };
		}),
		command: vi.fn(async (command: unknown) => {
			reach();
			const { clientId, body } = command as typeof POST;
			let at = state.posted.find((each) => each.clientId === clientId);
			if (!at) {
				at = { seq: 8 + state.posted.length, clientId, body };
				state.posted.push(at);
			}
			if (state.deaf) throw UNREACHED;
			return { reply: { reply: "posted", seq: at.seq, notDelivered: [] } };
		}),
		watch: vi.fn(() => {
			if (state.down) return Promise.reject(UNREACHED);
			return new Promise<unknown>((resolve) => watches.push(resolve));
		}),
	} satisfies PersonalCalls;
	let cursor = 0;
	return {
		state,
		calls,
		/** The held watch answers, with nothing new. */
		async answers() {
			watches.shift()?.({ answer: { answer: "watched", with: { gap: false, events: [], cursor: `k${++cursor}` } } });
			await vi.advanceTimersByTimeAsync(0);
		},
	};
}

function client(calls: PersonalCalls, posts: KeptPosts) {
	return createPersonalTeamClient({ organization: ORG, person: ME }, calls, {
		known: () => [],
		personName: "You",
		kept: posts,
	});
}

beforeEach(() => {
	vi.useFakeTimers({ now: NOW });
});
afterEach(() => {
	vi.useRealTimers();
});

describe("a post that got no answer", () => {
	it("leaves a teammate's question with Work while resending ordinary posts on reconnect", async () => {
		const there = server();
		const posts = keeper();
		const asked = client(there.calls, posts);
		const clientId = questionPostId({ organization: "org-pair" }, { seq: 3, editedAtMs: NOW });
		there.state.down = true;
		expect(await asked.command(ORG, { ...POST, clientId })).toEqual({ refused: { reason: "unavailable" } });
		expect(await asked.command(ORG, POST)).toEqual({ refused: { reason: "not_sent" } });
		expect(posts.list().map((post) => post.clientId)).toEqual([POST.clientId]);

		there.state.down = false;
		const stop = client(there.calls, posts).watch(ORG, () => {});
		await there.answers();
		expect(there.state.posted.map((post) => post.clientId)).toEqual([POST.clientId]);
		expect(await asked.tryAgain(ORG, clientId)).toBeNull();
		expect(there.calls.command).toHaveBeenCalledTimes(3);
		stop();
	});

	it("leaves no retry in another window when the host took Ask but its reply was lost", async () => {
		const there = server();
		const posts = keeper();
		const asked = client(there.calls, posts);
		const post = { ...POST, clientId: questionPostId({ organization: "org-pair" }, { seq: 4 }) };
		there.state.deaf = true;
		expect(await asked.command(ORG, post)).toEqual({ refused: { reason: "unavailable" } });
		expect(posts.list()).toEqual([]);
		there.state.deaf = false;
		await client(there.calls, posts).tryAllAgain(ORG, []);
		expect(there.calls.command).toHaveBeenCalledOnce();
		expect(await asked.command(ORG, post)).toMatchObject({ reply: "posted", seq: 8 });
		expect(there.state.posted).toHaveLength(1);
	});

	it("keeps the words across a request deadline and confirms the original post once", async () => {
		const there = server();
		const posts = keeper();
		const asked = client(there.calls, posts);
		const stop = asked.watch(ORG, () => {});
		const post = there.calls.command.getMockImplementation()!;
		there.calls.command.mockImplementationOnce(async (request) => {
			await post(request);
			throw UNREACHED;
		});
		expect(await asked.command(ORG, POST)).toEqual({ refused: { reason: "not_sent" } });
		expect(posts.list()).toEqual([kept({ after: 0 })]);
		await there.answers();
		expect(posts.list()).toEqual([]);
		expect(there.calls.command).toHaveBeenCalledOnce();
		stop();
	});

	it("is kept before it goes out, and no longer once the server answered", async () => {
		const there = server();
		const posts = keeper();
		const asked = client(there.calls, posts);
		const sending = asked.command(ORG, { ...POST });
		expect(posts.list()).toEqual([kept({ after: 0 })]);
		expect(await sending).toMatchObject({ reply: "posted", seq: 8 });
		expect(posts.list()).toEqual([]);
	});

	it("is kept from the newest message this app had read there", async () => {
		const there = server();
		there.state.posted = [{ seq: 41, clientId: "c-0", body: "earlier" }];
		const posts = keeper();
		const asked = client(there.calls, posts);
		await asked.query(ORG, { read: "timeline", conversation: CNV, range: { after: 0 }, limit: 50 });
		there.state.down = true;
		expect(await asked.command(ORG, { ...POST })).toEqual({ refused: { reason: "not_sent" } });
		expect(posts.list()).toEqual([kept({ after: 41 })]);
		expect(await asked.unsent(ORG)).toEqual([{ conversation: CNV, change: "post", message: "c-1", body: "B, please." }]);
	});

	it("in a thread goes out as it was written, and is not kept", async () => {
		const there = server();
		const posts = keeper();
		const reply = { ...POST, thread: 3 };
		await client(there.calls, posts).command(ORG, reply);
		expect(there.calls.command).toHaveBeenCalledExactlyOnceWith(reply);
		there.state.down = true;
		expect(await client(there.calls, posts).command(ORG, reply)).toEqual({ refused: { reason: "unavailable" } });
		expect(posts.list()).toEqual([]);
	});

	it("is not kept when the server refused it, or it may not go to a server", async () => {
		for (const error of [
			{ code: "team_refused", refusal: { refused: "denied" } },
			{ code: "cloud_task_private" },
			{ code: "team_not_allowed", because: "server.request" },
		]) {
			const there = server();
			there.calls.command.mockRejectedValueOnce(error);
			const posts = keeper();
			expect(await client(there.calls, posts).command(ORG, { ...POST })).toHaveProperty("refused");
			expect(posts.list()).toEqual([]);
		}
	});

	it("is not sent again when the server has it", async () => {
		const there = server();
		there.state.deaf = true;
		const posts = keeper();
		const asked = client(there.calls, posts);
		const stop = asked.watch(ORG, () => {});
		expect(await asked.command(ORG, { ...POST })).toEqual({ refused: { reason: "not_sent" } });
		there.state.deaf = false;
		await there.answers();
		expect(posts.list()).toEqual([]);
		expect(there.calls.command).toHaveBeenCalledTimes(1);
		stop();
	});

	it("is looked for on every page since it was written, not only on the first", async () => {
		const there = server();
		there.state.posted = Array.from({ length: 60 }, (_, at) => ({ seq: 8 + at, clientId: `other-${at}`, body: "x" }));
		there.state.posted.push({ seq: 68, clientId: "c-1", body: "B, please." });
		const posts = keeper([kept()]);
		const stop = client(there.calls, posts).watch(ORG, () => {});
		await there.answers();
		expect(posts.list()).toEqual([]);
		expect(there.calls.command).not.toHaveBeenCalled();
		expect(there.calls.query.mock.calls.map(([query]) => query)).toEqual([
			{ read: "timeline", conversation: CNV, range: { after: 7 }, limit: 50 },
			{ read: "timeline", conversation: CNV, range: { after: 57 }, limit: 50 },
		]);
		stop();
	});

	it("is left to the person when the server has a message this app can't show, since it may be this one", async () => {
		const there = server();
		const unshown = { answer: { answer: "messages", with: { messages: [], more: false, missing: 8 } } };
		there.calls.query.mockResolvedValue(unshown as never);
		const posts = keeper([kept({ atMs: 5 })]);
		const asked = client(there.calls, posts);
		const stop = asked.watch(ORG, () => {});
		await there.answers();
		expect(posts.list()).toEqual([kept({ atMs: 5 })]);
		expect((await asked.unsent(ORG)) as object[]).toEqual([expect.not.objectContaining({ notSent: expect.anything() })]);
		expect(there.calls.command).not.toHaveBeenCalled();
		stop();
	});

	it("is not taken for there by someone else's message under its id", async () => {
		const there = server();
		there.state.posted = [{ seq: 8, clientId: "c-1", body: "mine", author: "prn-agent" }];
		const posts = keeper([kept({ atMs: 5 })]);
		const asked = client(there.calls, posts);
		const stop = asked.watch(ORG, () => {});
		await there.answers();
		expect(await asked.unsent(ORG)).toMatchObject([{ message: "c-1", notSent: LATE }]);
		stop();
	});

	it("goes out again by itself while it is new, under the same id", async () => {
		const there = server();
		const posts = keeper([kept({ atMs: NOW - RESEND_WITHIN_MS + 1 })]);
		const stop = client(there.calls, posts).watch(ORG, () => {});
		await there.answers();
		expect(there.calls.command).toHaveBeenCalledExactlyOnceWith({ ...POST });
		expect(posts.list()).toEqual([]);
		stop();
	});

	it("keeps which message it answers and what was chosen there, and goes out again with both", async () => {
		const there = server();
		there.state.down = true;
		const posts = keeper();
		const asked = client(there.calls, posts);
		const answer = { ...POST, body: "", answers: { seq: 5, value: { kind: "select" as const, optionIds: ["o2"] } } };
		expect(await asked.command(ORG, answer)).toEqual({ refused: { reason: "not_sent" } });
		expect(posts.list()).toEqual([kept({ after: 0, body: "", answers: answer.answers })]);
		expect(await asked.unsent(ORG)).toMatchObject([{ message: "c-1", answers: answer.answers }]);
		there.state.down = false;
		there.calls.command.mockClear();
		const stop = asked.watch(ORG, () => {});
		await there.answers();
		expect(there.calls.command).toHaveBeenCalledExactlyOnceWith(answer);
		expect(posts.list()).toEqual([]);
		stop();
	});

	it("keeps its words when the server refuses it as it goes out by itself", async () => {
		const there = server();
		there.calls.command.mockRejectedValueOnce({ code: "team_refused", refusal: { refused: "denied" } });
		const posts = keeper([kept()]);
		const asked = client(there.calls, posts);
		const stop = asked.watch(ORG, () => {});
		await there.answers();
		await there.answers();
		expect(there.calls.command).toHaveBeenCalledTimes(1);
		expect(await asked.unsent(ORG)).toMatchObject([{ message: "c-1", body: "B, please.", notSent: { reason: "denied" } }]);
		stop();
	});

	it("does not go out by itself once it is old, or from a later time than now: it is told as not sent", async () => {
		for (const atMs of [NOW - RESEND_WITHIN_MS, NOW + 60_000]) {
			const there = server();
			const posts = keeper([kept({ atMs })]);
			const asked = client(there.calls, posts);
			const stop = asked.watch(ORG, () => {});
			await there.answers();
			await there.answers();
			expect(there.calls.command).not.toHaveBeenCalled();
			// Looked for once: the server's word on it is known.
			expect(there.calls.query).toHaveBeenCalledTimes(1);
			expect(await asked.unsent(ORG)).toEqual([
				{ conversation: CNV, change: "post", message: "c-1", body: "B, please.", notSent: LATE },
			]);
			stop();
		}
	});

	it("stays as it is while the server can't say whether it has it", async () => {
		const there = server();
		there.calls.query.mockRejectedValueOnce(UNREACHED);
		const posts = keeper([kept({ atMs: NOW - RESEND_WITHIN_MS })]);
		const stop = client(there.calls, posts).watch(ORG, () => {});
		await there.answers();
		expect(posts.list()).toEqual([kept({ atMs: NOW - RESEND_WITHIN_MS })]);
		expect(there.calls.command).not.toHaveBeenCalled();
		stop();
	});

	it("is kept when the server's reply to it can't be read, since it may have arrived", async () => {
		for (const code of ["team_host_error", "team_unreachable"]) {
			const there = server();
			const posts = keeper();
			there.calls.command.mockRejectedValueOnce({ code });
			expect(await client(there.calls, posts).command(ORG, { ...POST })).toEqual({ refused: { reason: "not_sent" } });
			expect(posts.list()).toEqual([kept({ after: 0 })]);
		}
	});

	it("is left to the person once the server refuses to say, and not looked for again", async () => {
		const there = server();
		there.calls.query.mockResolvedValue({ refused: { refused: "denied" } } as never);
		const posts = keeper([kept()]);
		const asked = client(there.calls, posts);
		const stop = asked.watch(ORG, () => {});
		await there.answers();
		await there.answers();
		expect(posts.list()).toEqual([kept()]);
		expect((await asked.unsent(ORG)) as object[]).toEqual([expect.not.objectContaining({ notSent: expect.anything() })]);
		expect(there.calls.query).toHaveBeenCalledTimes(1);
		expect(there.calls.command).not.toHaveBeenCalled();
		stop();
	});

	it("stays as it is while the server is busy or its own storage fails", async () => {
		for (const error of [
			{ code: "team_refused", refusal: { refused: "busy", why: { retryAfterMs: 5 } } },
			{ code: "team_hosting_failed", because: "server_storage" },
			{ code: "team_host_error" },
		]) {
			const there = server();
			there.calls.query.mockRejectedValueOnce(error);
			const posts = keeper([kept()]);
			const stop = client(there.calls, posts).watch(ORG, () => {});
			await there.answers();
			expect(posts.list()).toEqual([kept()]);
			expect(there.calls.command).not.toHaveBeenCalled();
			stop();
		}
	});

	it("is left to the person when a server that is there goes on not saying", async () => {
		const there = server();
		there.calls.query.mockRejectedValue({ code: "team_host_error" });
		const posts = keeper([kept()]);
		const asked = client(there.calls, posts);
		const stop = asked.watch(ORG, () => {});
		for (let turn = 0; turn < 9; turn += 1) await there.answers();
		expect(posts.list()).toEqual([kept()]);
		for (let turn = 0; turn < 20; turn += 1) await there.answers();
		expect(posts.list()).toEqual([kept()]);
		expect((await asked.unsent(ORG)) as object[]).toEqual([expect.not.objectContaining({ notSent: expect.anything() })]);
		expect(there.calls.query).toHaveBeenCalledTimes(10);
		expect(there.calls.command).not.toHaveBeenCalled();
		stop();
	});

	it("waits for as long as the server is out of reach", async () => {
		const there = server();
		there.calls.query.mockRejectedValue(UNREACHED);
		const posts = keeper([kept()]);
		const stop = client(there.calls, posts).watch(ORG, () => {});
		for (let turn = 0; turn < 30; turn += 1) await there.answers();
		expect(posts.list()).toEqual([kept()]);
		stop();
	});

	it("is looked for on a bounded number of pages, whatever the server goes on naming", async () => {
		const there = server();
		there.calls.query.mockImplementation(async (query: unknown) => {
			const { range } = query as { range: { after: number } };
			const message = { id: "msg", conversation: CNV, seq: range.after + 1, author: "prn-agent", body: "x", mentions: [], clientId: "x", createdAtMs: 1 };
			return { answer: { answer: "messages", with: { messages: [message], more: true } } };
		});
		const posts = keeper([kept()]);
		const asked = client(there.calls, posts);
		const stop = asked.watch(ORG, () => {});
		await there.answers();
		await there.answers();
		expect(there.calls.query.mock.calls.length).toBeLessThanOrEqual(20);
		expect(posts.list()).toEqual([kept()]);
		expect((await asked.unsent(ORG)) as object[]).toEqual([expect.not.objectContaining({ notSent: expect.anything() })]);
		stop();
	});

	describe("while the server is asked for it", () => {
		/** A lookup that answers only when told: the server does not have it. */
		const lookup = (there: ReturnType<typeof server>) => {
			let answer = () => {};
			there.calls.query.mockImplementationOnce(
				() =>
					new Promise((resolve) => {
						answer = () => resolve({ answer: { answer: "messages", with: { messages: [], more: false } } });
					}),
			);
			return async () => {
				answer();
				await vi.advanceTimersByTimeAsync(0);
			};
		};

		it("does not go out once the person took it back", async () => {
			const there = server();
			const says = lookup(there);
			const posts = keeper([kept()]);
			const stop = client(there.calls, posts).watch(ORG, () => {});
			await there.answers();
			posts.drop("c-1");
			await says();
			expect(there.calls.command).not.toHaveBeenCalled();
			expect(posts.list()).toEqual([]);
			stop();
		});

		it("is not told as not sent once the person sent it themselves", async () => {
			const there = server();
			const says = lookup(there);
			const posts = keeper([kept({ atMs: 5 })]);
			const asked = client(there.calls, posts);
			const stop = asked.watch(ORG, () => {});
			await there.answers();
			expect(await asked.tryAgain(ORG, "c-1")).toMatchObject({ reply: "posted" });
			await says();
			expect(posts.list()).toEqual([]);
			expect(there.calls.command).toHaveBeenCalledTimes(1);
			stop();
		});
	});

	it("stays with the person who took it back while it went out, when the server refuses it", async () => {
		const there = server();
		let refuse = () => {};
		there.calls.command.mockImplementationOnce(
			() =>
				new Promise((_, reject) => {
					refuse = () => reject({ code: "team_refused", refusal: { refused: "denied" } });
				}),
		);
		const posts = keeper([kept()]);
		const stop = client(there.calls, posts).watch(ORG, () => {});
		await there.answers();
		posts.drop("c-1");
		refuse();
		await vi.advanceTimersByTimeAsync(0);
		expect(posts.list()).toEqual([]);
		stop();
	});

	it("has the view read again once something became of it", async () => {
		const there = server();
		const posts = keeper([kept()]);
		const heard: TeamWatched[] = [];
		const stop = client(there.calls, posts).watch(ORG, (watched) => heard.push(watched));
		await there.answers();
		expect(heard).toEqual([expect.objectContaining({ gap: true })]);
		await there.answers();
		expect(heard).toHaveLength(1);
		stop();
	});

	it("is settled once by two watches of one client", async () => {
		const there = server();
		const asked = client(there.calls, keeper([kept()]));
		const stops = [asked.watch(ORG, () => {}), asked.watch(ORG, () => {})];
		await Promise.all([there.answers(), there.answers()]);
		expect(there.calls.command).toHaveBeenCalledTimes(1);
		for (const stop of stops) stop();
	});

	it("is settled by one window at a time, since the windows keep it together", async () => {
		const there = server();
		const posts = keeper([kept()]);
		const stops = [client(there.calls, posts), client(there.calls, posts)].map((window) => window.watch(ORG, () => {}));
		await Promise.all([there.answers(), there.answers()]);
		expect(there.calls.query).toHaveBeenCalledTimes(1);
		expect(there.calls.command).toHaveBeenCalledTimes(1);
		expect(posts.list()).toEqual([]);
		for (const stop of stops) stop();
	});

	it("goes out when the person says so, however old it is", async () => {
		const there = server();
		const posts = keeper([kept({ atMs: 5, notSent: LATE })]);
		const asked = client(there.calls, posts);
		there.state.down = true;
		expect(await asked.tryAgain(ORG, "c-1")).toEqual({ refused: { reason: "not_sent" } });
		expect(posts.list()).toHaveLength(1);
		there.state.down = false;
		expect(await asked.tryAgain(ORG, "c-1")).toMatchObject({ reply: "posted" });
		expect(there.calls.command).toHaveBeenLastCalledWith({ ...POST });
		expect(posts.list()).toEqual([]);
		expect(await asked.tryAgain(ORG, "c-1")).toBeNull();
	});

	it("sent again by the person is looked for like any other when its answer is lost", async () => {
		for (const again of ["one", "all"]) {
			const there = server();
			there.state.deaf = true;
			const posts = keeper([kept({ atMs: 5 })]);
			const asked = client(there.calls, posts);
			if (again === "one") await asked.tryAgain(ORG, "c-1");
			else await asked.tryAllAgain(ORG, []);
			// It may be there: it is not told as not sent. It counts as new from
			// the person's word to send it.
			expect(posts.list()).toEqual([kept({ atMs: 5, againMs: NOW })]);
			there.state.deaf = false;
			const stop = asked.watch(ORG, () => {});
			await there.answers();
			expect(posts.list()).toEqual([]);
			expect(there.state.posted).toHaveLength(1);
			stop();
		}
	});

	it("is not sent again when the person tries it and the server has it after all", async () => {
		const there = server();
		there.state.posted = [{ seq: 8, clientId: "c-1", body: "B, please." }];
		const posts = keeper([kept()]);
		expect(await client(there.calls, posts).tryAgain(ORG, "c-1")).toBeNull();
		expect(posts.list()).toEqual([]);
		expect(there.calls.command).not.toHaveBeenCalled();
	});

	it("goes out under its id when the person tries it and the server won't say whether it has it", async () => {
		const there = server();
		there.calls.query.mockResolvedValue({ refused: { refused: "denied" } } as never);
		there.state.posted = [{ seq: 8, clientId: "c-1", body: "B, please." }];
		const posts = keeper([kept()]);
		const asked = client(there.calls, posts);
		// Refused, it may be there all the same: its words are not handed back.
		for (const refused of ["busy", "denied"]) {
			there.calls.command.mockRejectedValueOnce({ code: "team_refused", refusal: { refused } });
			expect(await asked.tryAgain(ORG, "c-1")).toEqual({ refused: { reason: refused } });
			expect(posts.list()).toEqual([kept({ againMs: NOW })]);
			expect(await asked.unsent(ORG)).toMatchObject([{ message: "c-1", body: "B, please." }]);
			await asked.letGo?.(ORG, "c-1");
			expect(posts.list()).toHaveLength(1);
		}
		expect(await asked.tryAgain(ORG, "c-1")).toMatchObject({ reply: "posted", seq: 8 });
		expect(there.state.posted).toHaveLength(1);
		expect(posts.list()).toEqual([]);
	});

	it("is looked for again by a client that starts anew, also when the server wouldn't say before", async () => {
		const there = server();
		there.state.posted = [{ seq: 8, clientId: "c-1", body: "B, please." }];
		there.calls.query.mockResolvedValueOnce({ refused: { refused: "denied" } } as never);
		const posts = keeper([kept()]);
		const stop = client(there.calls, posts).watch(ORG, () => {});
		await there.answers();
		await there.answers();
		expect(posts.list()).toHaveLength(1);
		stop();
		const again = server();
		again.state.posted = there.state.posted;
		const stopAgain = client(again.calls, posts).watch(ORG, () => {});
		await again.answers();
		expect(posts.list()).toEqual([]);
		stopAgain();
	});

	it("is not told as not sent by another window while the person's word sends it", async () => {
		const there = server();
		const posts = keeper([kept({ atMs: 5 })]);
		let arrive = () => {};
		const { command } = there.calls;
		const post = command.getMockImplementation();
		command.mockImplementationOnce((given: unknown) => new Promise((resolve) => {
			arrive = () => resolve(post?.(given) as never);
		}));
		const sending = client(there.calls, posts).tryAgain(ORG, "c-1");
		await vi.advanceTimersByTimeAsync(0);
		expect(command).toHaveBeenCalledTimes(1);
		const other = client(there.calls, posts);
		const stop = other.watch(ORG, () => {});
		await there.answers();
		// Sent there too, under the same id, or left alone: in no box again.
		expect(posts.list().filter(({ notSent }) => notSent)).toEqual([]);
		arrive();
		await sending;
		expect(there.state.posted).toHaveLength(1);
		expect(posts.list()).toEqual([]);
		stop();
	});

	it("goes out in the order written, also when the first was tried again in vain", async () => {
		const there = server();
		const posts = keeper([
			kept({ clientId: "c-1", body: "first", atMs: NOW - 2_000 }),
			kept({ clientId: "c-2", body: "second", atMs: NOW - 1_000 }),
		]);
		const asked = client(there.calls, posts);
		there.calls.command.mockRejectedValueOnce(new Error("gone"));
		expect(await asked.tryAgain(ORG, "c-1")).toEqual({ refused: { reason: "not_sent" } });
		expect(await asked.unsent(ORG)).toMatchObject([{ body: "first" }, { body: "second" }]);
		const stop = asked.watch(ORG, () => {});
		await there.answers();
		expect(there.state.posted.map(({ body }) => body)).toEqual(["first", "second"]);
		stop();
	});

	it("is not sent when the person took it back while the server was asked for it", async () => {
		const there = server();
		const posts = keeper([kept({ notSent: LATE })]);
		const trying = client(there.calls, posts).tryAgain(ORG, "c-1");
		posts.drop("c-1");
		expect(await trying).toBeNull();
		expect(there.calls.command).not.toHaveBeenCalled();
		expect(posts.list()).toEqual([]);
	});

	it("tells whoever shows it of each change, until they stop listening", async () => {
		const posts = keeper([kept()]);
		const asked = client(server().calls, posts);
		const heard = vi.fn();
		const stop = asked.onUnsent?.(ORG, heard);
		posts.drop("c-1");
		expect(heard).toHaveBeenCalledTimes(1);
		stop?.();
		posts.put(kept());
		expect(heard).toHaveBeenCalledTimes(1);
	});

	it("does not go out with the others once the person took it back", async () => {
		const there = server();
		const posts = keeper([kept(), kept({ clientId: "c-2", atMs: NOW + 1 })]);
		const asked = client(there.calls, posts);
		const again = asked.tryAllAgain(ORG, []);
		posts.drop("c-2");
		expect(await again).toEqual({ answered: 1, refused: [], unsent: 0 });
		expect(there.state.posted.map(({ clientId }) => clientId)).toEqual(["c-1"]);
		expect(posts.list()).toEqual([]);
	});

	it("is looked for also when another window took it for not sent before it arrived", async () => {
		const there = server();
		there.state.deaf = true;
		const posts = keeper([kept({ atMs: 5, notSent: LATE })]);
		const asked = client(there.calls, posts);
		const again = asked.tryAgain(ORG, "c-1");
		posts.put(kept({ atMs: 5, notSent: LATE }));
		expect(await again).toEqual({ refused: { reason: "not_sent" } });
		expect(posts.list()).toEqual([kept({ atMs: 5, againMs: NOW })]);
	});

	it("is left to the person when the server breaks off late in every lookup", async () => {
		const there = server();
		there.calls.query.mockImplementation(async (query: unknown) => {
			const { after } = (query as { range: { after: number } }).range;
			if (after > 7) throw UNREACHED;
			const message = { id: "m", conversation: CNV, seq: 8, author: "prn-agent", body: "x", mentions: [], clientId: "x", createdAtMs: 1 };
			return { answer: { answer: "messages", with: { messages: [message], more: true } } };
		});
		const posts = keeper([kept()]);
		const asked = client(there.calls, posts);
		const stop = asked.watch(ORG, () => {});
		for (let turn = 0; turn < 20; turn += 1) await there.answers();
		expect(posts.list()).toEqual([kept()]);
		expect((await asked.unsent(ORG)) as object[]).toEqual([expect.not.objectContaining({ notSent: expect.anything() })]);
		expect(there.calls.query).toHaveBeenCalledTimes(20);
		stop();
	});

	it("keeps the files it carries, and goes out again with them", async () => {
		const attachments = [{ id: "att-1", name: "plan.md", mediaType: "text/markdown", bytes: 9, sha256: "ab" }];
		const there = server();
		there.state.down = true;
		const posts = keeper();
		const asked = client(there.calls, posts);
		await asked.command(ORG, { ...POST, attachments });
		expect(posts.list()).toEqual([kept({ after: 0, attachments })]);
		expect(await asked.unsent(ORG)).toMatchObject([{ message: "c-1", attachments }]);
		there.state.down = false;
		await asked.tryAgain(ORG, "c-1");
		expect(there.calls.command).toHaveBeenLastCalledWith({ ...POST, attachments: ["att-1"] });
	});

	it("is looked for from the newest message read there, as long as that is remembered", async () => {
		const there = server();
		const posts = keeper();
		const asked = client(there.calls, posts);
		there.calls.query.mockImplementation(async (query: unknown) => {
			const { conversation } = query as { conversation: string };
			const message = { id: "m", conversation, seq: 41, author: "prn-agent", body: "x", mentions: [], clientId: "x", createdAtMs: 1 };
			return { answer: { answer: "messages", with: { messages: [message], more: false } } };
		});
		for (let at = 0; at <= 1_000; at += 1)
			await asked.query(ORG, { read: "timeline", conversation: `cnv-${at}`, range: { after: 0 }, limit: 50 });
		there.state.down = true;
		for (const at of [0, 1, 1_000]) await asked.command(ORG, { ...POST, conversation: `cnv-${at}`, clientId: `c-${at}` });
		expect(posts.list().map(({ after }) => after)).toEqual([0, 41, 41]);
	});

	it("goes out with the others in the order they were written, up to one that gets no answer", async () => {
		const there = server();
		const posts = keeper([
			kept({ clientId: "c-2", atMs: NOW + 1 }),
			kept(),
			kept({ clientId: "c-3", atMs: NOW + 2, conversation: "cnv-closed" }),
		]);
		const asked = client(there.calls, posts);
		there.calls.command.mockRejectedValueOnce({ code: "team_refused", refusal: { refused: "denied" } });
		expect(await asked.tryAllAgain(ORG, ["cnv-closed"])).toEqual({
			answered: 1,
			refused: [{ message: "c-1", notice: { reason: "denied" } }],
			unsent: 0,
		});
		expect(posts.list().map((each) => each.clientId).sort()).toEqual(["c-1", "c-3"]);
		there.state.down = true;
		// The refused one is told with its reason, and waits for the person.
		expect(await asked.tryAllAgain(ORG, [])).toEqual({ answered: 0, refused: [], unsent: 1 });
	});

	it("stays with the reason when the server refuses it, until the person lets go of it", async () => {
		const there = server();
		const posts = keeper([kept()]);
		const asked = client(there.calls, posts);
		const why = { reason: "unknown_attachment" };
		there.calls.command.mockRejectedValueOnce({ code: "team_refused", refusal: { refused: "unknown_attachment" } });
		expect(await asked.tryAgain(ORG, "c-1")).toEqual({ refused: why });
		expect(posts.list()).toEqual([kept({ againMs: NOW, notSent: why })]);
		expect(await asked.unsent(ORG)).toMatchObject([{ message: "c-1", body: "B, please.", notSent: why }]);
		await asked.letGo?.(ORG, "c-1");
		expect(posts.list()).toEqual([]);
	});

	it("is not let go of while it may have arrived", async () => {
		const posts = keeper([kept()]);
		const asked = client(server().calls, posts);
		await asked.letGo?.(ORG, "c-1");
		expect(posts.list()).toEqual([kept()]);
	});

	describe("that lost a file", () => {
		const gone = { reason: "unknown_attachment" };

		it("is looked for, and does not go out without it", async () => {
			const there = server();
			const posts = keeper([kept({ incomplete: true })]);
			const asked = client(there.calls, posts);
			const stop = asked.watch(ORG, () => {});
			await there.answers();
			expect(there.calls.query).toHaveBeenCalled();
			expect(there.state.posted).toEqual([]);
			expect(posts.list()).toEqual([kept({ incomplete: true, notSent: gone })]);
			stop();
		});

		it("is looked for, not sent, when the person tries it again", async () => {
			const there = server();
			const posts = keeper([kept({ incomplete: true })]);
			const asked = client(there.calls, posts);
			there.state.down = true;
			expect(await asked.tryAgain(ORG, "c-1")).toEqual({ refused: { reason: "not_sent" } });
			expect(posts.list()).toEqual([kept({ incomplete: true })]);
			there.state.down = false;
			expect(await asked.tryAgain(ORG, "c-1")).toEqual({ refused: gone });
			expect(there.calls.command).not.toHaveBeenCalled();
			// It had arrived whole: nothing is left to send.
			const whole = keeper([kept({ incomplete: true })]);
			there.state.posted = [{ seq: 8, clientId: "c-1", body: "B, please." }];
			expect(await client(there.calls, whole).tryAgain(ORG, "c-1")).toBeNull();
			expect(whole.list()).toEqual([]);
		});
	});
});
