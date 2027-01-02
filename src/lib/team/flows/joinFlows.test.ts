import { describe, expect, it, vi } from "vitest";
import {
	createJoinFlows,
	READ_AGAIN_MS,
	type TeamJoinCalls,
	type Timers,
} from "@/lib/team/flows/joinFlows";

/** Timers a test runs by hand. */
function manualTimers() {
	let next = 1;
	const due = new Map<number, { run: () => void; ms: number }>();
	const timers: Timers = {
		set: (run, ms) => {
			const handle = next++;
			due.set(handle, { run, ms });
			return handle;
		},
		clear: (handle) => {
			due.delete(handle);
		},
	};
	const tick = async () => {
		const runs = [...due.values()];
		due.clear();
		for (const each of runs) each.run();
		await settle();
	};
	return { timers, due, tick };
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

/** The device client's join commands, each answering what a test gives. */
function scripted(overrides: Partial<TeamJoinCalls> = {}) {
	const none = () => Promise.resolve(null);
	const calls: TeamJoinCalls = {
		invite: vi.fn(none),
		invites: vi.fn(() => Promise.resolve([])),
		cancelInvite: vi.fn(none),
		waiting: vi.fn(() => Promise.resolve([])),
		admit: vi.fn(none),
		refuse: vi.fn(none),
		readLink: vi.fn(none),
		join: vi.fn(none),
		joins: vi.fn(() => Promise.resolve([])),
		confirmMatch: vi.fn(none),
		cancelJoin: vi.fn(none),
		dismissJoin: vi.fn(none),
		...overrides,
	};
	return calls;
}

const JOIN = {
	id: "j-1",
	organizationName: "Harbor",
	inviterName: "Ada",
	displayName: "Zoe",
	routeChanged: false,
};

describe("the join half of the workspace flows", () => {
	it("reads what each command answers as the view's outcome", async () => {
		const calls = scripted({
			invite: vi.fn(() =>
				Promise.resolve({ link: "dure://join/abc", expiresAtMs: 5 }),
			),
			admit: vi.fn(() => Promise.resolve({ leftOut: ["c-plans"] })),
			readLink: vi.fn(() =>
				Promise.resolve({
					organizationName: "Harbor",
					inviterName: "Ada",
					expiresAtMs: 9,
				}),
			),
			join: vi.fn(() => Promise.resolve({ join: "j-1" })),
		});
		const { actions } = createJoinFlows(calls, manualTimers().timers);
		expect(
			await actions.invite("o-1", { role: "member", conversations: ["c-1"] }),
		).toEqual({
			taken: true,
			link: "dure://join/abc",
			expiresAtMs: 5,
		});
		expect(calls.invite).toHaveBeenCalledWith("o-1", "member", ["c-1"]);
		expect(await actions.admit("o-1", "p-zoe")).toEqual({
			taken: true,
			leftOut: ["c-plans"],
		});
		expect(await actions.readLink("dure://join/abc")).toEqual({
			taken: true,
			invite: {
				organizationName: "Harbor",
				inviterName: "Ada",
				expiresAtMs: 9,
			},
		});
		expect(await actions.join("dure://join/abc", "Zoe")).toEqual({
			taken: true,
			join: "j-1",
		});
		expect(calls.join).toHaveBeenCalledWith("dure://join/abc", "Zoe");
		expect(await actions.cancelInvite("o-1", "key")).toEqual({ taken: true });
	});

	it("tells a refusal by the reason the device client gives, and an answer that does not read as such", async () => {
		const calls = scripted({
			readLink: vi.fn(() =>
				Promise.reject({ code: "team_not_allowed", because: "link.spent" }),
			),
			admit: vi.fn(() =>
				Promise.reject({ code: "team_not_confirmed", because: "cancelled" }),
			),
			refuse: vi.fn(() =>
				Promise.reject({
					code: "team_refused",
					refusal: { refused: "join_refused" },
				}),
			),
			invite: vi.fn(() => Promise.resolve({ link: 7 })),
			confirmMatch: vi.fn(() => Promise.reject({ code: "team_unreachable" })),
		});
		const { actions } = createJoinFlows(calls, manualTimers().timers);
		expect(await actions.readLink("x")).toEqual({
			taken: false,
			notice: { reason: "link.spent" },
		});
		expect(await actions.admit("o-1", "p-zoe")).toEqual({
			taken: false,
			notice: { reason: "presence.cancelled" },
		});
		expect(await actions.refuse("o-1", "p-zoe")).toEqual({
			taken: false,
			notice: { reason: "join_refused" },
		});
		expect(
			await actions.invite("o-1", { role: "member", conversations: [] }),
		).toEqual({
			taken: false,
			notice: { reason: "unreadable" },
		});
		expect(await actions.confirmMatch("j-1")).toEqual({
			taken: false,
			notice: { reason: "unavailable" },
		});
	});

	it("keeps a workspace's invites and waiting joins as read, leaving out what does not read", async () => {
		const calls = scripted({
			invites: vi.fn(() =>
				Promise.resolve([
					{ key: "k-1", role: "member", conversations: [], expiresAtMs: 5 },
					{ key: "k-2", role: "admin", conversations: [], expiresAtMs: 5 },
				]),
			),
			waiting: vi.fn(() =>
				Promise.resolve([
					{
						principal: "p-zoe",
						displayName: "Zoe",
						handle: "zoe",
						role: "member",
						stage: "ready",
						looksLike: [{ name: "Zoë", handle: "zoe2" }, { name: 3 }],
						expiresAtMs: 5,
					},
					{ principal: "p-x", stage: "answered" },
				]),
			),
		});
		const flows = createJoinFlows(calls, manualTimers().timers);
		await flows.refreshWorkspace("o-1");
		const { invites, waiting } = flows.getSnapshot();
		expect(invites.get("o-1")?.map((invite) => invite.key)).toEqual(["k-1"]);
		expect(waiting.get("o-1")).toEqual([
			{
				principal: "p-zoe",
				displayName: "Zoe",
				handle: "zoe",
				role: "member",
				stage: "ready",
				looksLike: [{ name: "Zoë", handle: "zoe2" }],
				expiresAtMs: 5,
			},
		]);
	});

	it("takes no end of an invite that a date can't hold", async () => {
		const preview = (expiresAtMs: number) => ({ organizationName: "Acme", inviterName: "Mina", expiresAtMs });
		const read = async (expiresAtMs: number) => {
			const calls = scripted({ readLink: vi.fn(() => Promise.resolve(preview(expiresAtMs))) });
			const { actions } = createJoinFlows(calls);
			return (await actions.readLink("dure://join/abc")).taken;
		};
		expect(await read(8.64e15)).toBe(true);
		expect(await read(8.64e15 + 1)).toBe(false);
	});

	it("reads this app's joins again while one goes on, and stops once each is joined or ended", async () => {
		const answers = [
			[{ ...JOIN, progress: { stage: "waiting" } }],
			[
				{
					...JOIN,
					progress: {
						stage: "code",
						code: "802669",
						admitted: false,
						matched: true,
					},
				},
			],
			[{ ...JOIN, progress: { stage: "joined", organization: "o-1" } }],
		];
		let read = 0;
		const calls = scripted({
			joins: vi.fn(() =>
				Promise.resolve(answers[Math.min(read++, answers.length - 1)]),
			),
		});
		const clock = manualTimers();
		const flows = createJoinFlows(calls, clock.timers);
		const changed = vi.fn();
		flows.subscribe(changed);
		await flows.refreshJoins();
		expect(flows.getSnapshot().joins[0]?.progress).toEqual({
			stage: "waiting",
		});
		expect([...clock.due.values()].map((each) => each.ms)).toEqual([
			READ_AGAIN_MS,
		]);
		await clock.tick();
		expect(flows.getSnapshot().joins[0]?.progress).toEqual({
			stage: "code",
			code: "802669",
			admitted: false,
			matched: true,
		});
		await clock.tick();
		expect(flows.getSnapshot().joins[0]?.progress.stage).toBe("joined");
		expect(clock.due.size).toBe(0);
		expect(calls.joins).toHaveBeenCalledTimes(3);
		expect(changed).toHaveBeenCalled();
	});

	it("never shows a code that is not six digits, nor a join that does not read", async () => {
		const calls = scripted({
			joins: vi.fn(() =>
				Promise.resolve([
					{
						...JOIN,
						progress: {
							stage: "code",
							code: "12345x",
							admitted: false,
							matched: false,
						},
					},
					{
						...JOIN,
						id: "j-2",
						progress: { stage: "ended", reason: "join_refused" },
					},
					{ id: "j-3" },
				]),
			),
		});
		const flows = createJoinFlows(calls, manualTimers().timers);
		await flows.refreshJoins();
		expect(flows.getSnapshot().joins.map((join) => join.id)).toEqual(["j-2"]);
	});

	it("checks a link again at expiry while Work is open and accepts a replacement from the host", async () => {
		const clock = manualTimers();
		const now = vi.spyOn(Date, "now").mockReturnValue(100);
		const first = { key: "a", role: "member", conversations: ["c"], expiresAtMs: 150 };
		const other = { ...first, key: "b", expiresAtMs: 250 };
		const invites = vi.fn().mockResolvedValueOnce([first]).mockResolvedValueOnce([other]);
		const flows = createJoinFlows(scripted({ invites }), clock.timers);
		try {
			await flows.refreshWorkspace("o");
			flows.followWaiting("o");
			await settle();
			expect(invites).toHaveBeenCalledTimes(1);
			now.mockReturnValue(150);
			await clock.tick();
			expect(flows.getSnapshot().invites.get("o")).toEqual([other]);
			await clock.tick();
			expect(invites).toHaveBeenCalledTimes(2);
		} finally {
			flows.dispose();
			now.mockRestore();
		}
	});

	it("follows who waits while a window shows it, once however many follow, until the last stops", async () => {
		const calls = scripted();
		const clock = manualTimers();
		const flows = createJoinFlows(calls, clock.timers);
		const stopOne = flows.followWaiting("o-1");
		const stopTwo = flows.followWaiting("o-1");
		await settle();
		expect(calls.waiting).toHaveBeenCalledTimes(1);
		await clock.tick();
		expect(calls.waiting).toHaveBeenCalledTimes(2);
		stopOne();
		stopOne();
		await clock.tick();
		expect(calls.waiting).toHaveBeenCalledTimes(3);
		stopTwo();
		expect(clock.due.size).toBe(0);
		await clock.tick();
		expect(calls.waiting).toHaveBeenCalledTimes(3);
	});

	it("keeps one reader when a window stops and follows again while a reading is out", async () => {
		let release: (value: unknown) => void = () => {};
		const answers: Array<Promise<unknown>> = [
			new Promise((resolve) => {
				release = resolve;
			}),
		];
		const calls = scripted({
			waiting: vi.fn(() => answers.shift() ?? Promise.resolve([])),
		});
		const clock = manualTimers();
		const flows = createJoinFlows(calls, clock.timers);
		// As a remount does: the first reading is still out when the next
		// window follows.
		const stop = flows.followWaiting("o-1");
		stop();
		flows.followWaiting("o-1");
		await settle();
		release([]);
		await settle();
		expect(clock.due.size).toBe(1);
		await clock.tick();
		expect(clock.due.size).toBe(1);
		expect(calls.waiting).toHaveBeenCalledTimes(3);
	});

	it("lets only the newest reading land, and reads nothing more once disposed", async () => {
		let release: (value: unknown) => void = () => {};
		const slow = new Promise((resolve) => {
			release = resolve;
		});
		const answers: Array<Promise<unknown>> = [
			slow,
			Promise.resolve([
				{ ...JOIN, progress: { stage: "ended", reason: "join.cancelled" } },
			]),
		];
		const calls = scripted({
			joins: vi.fn(() => answers.shift() ?? Promise.resolve([])),
		});
		const clock = manualTimers();
		const flows = createJoinFlows(calls, clock.timers);
		const first = flows.refreshJoins();
		await flows.refreshJoins();
		release([{ ...JOIN, progress: { stage: "waiting" } }]);
		await first;
		expect(flows.getSnapshot().joins[0]?.progress.stage).toBe("ended");
		flows.followWaiting("o-1");
		await settle();
		flows.dispose();
		expect(clock.due.size).toBe(0);
	});
});
