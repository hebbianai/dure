import { describe, expect, it, vi } from "vitest";
import {
	askedProject,
	createProjectDecisions,
	projectName,
	readDecision,
	type TeamDecision,
} from "@/lib/team/projectDecisions";

const PROJECT = "/work/dure/.git";

const decision = (number: number, extra: Partial<TeamDecision> = {}): TeamDecision => ({
	number,
	project: PROJECT,
	question: `Question ${number}?`,
	answer: `Answer ${number}`,
	askedBy: "prn-lead",
	decidedAtMs: 1_000 + number,
	conversation: "dm-1",
	seq: number * 2,
	...extra,
});

const answered = (list: readonly unknown[]) => ({ schemaVersion: 1, answer: { answer: "decisions", with: list } });

/** A backend whose list of `PROJECT` is `list` at each read, and whose
 * commands reply as `reply` says. */
function backend(list: () => readonly unknown[], reply: (command: unknown) => unknown = () => ({ reply: "done" })) {
	const query = vi.fn(async (_asked: unknown) => answered(list()));
	const command = vi.fn(async (change: unknown) => ({ schemaVersion: 1, reply: reply(change) }));
	return { query, command };
}

describe("what the person decided for a project", () => {
	it("is read in the core's form, and one it can't read is left out", async () => {
		expect(readDecision(decision(1))).toEqual(decision(1));
		for (const broken of [
			{ ...decision(2), number: "2" },
			{ ...decision(2), answer: undefined },
			{ ...decision(2), decidedAtMs: -1 },
			{ ...decision(2), seq: 1.5 },
			"decision",
		])
			expect(readDecision(broken)).toBeUndefined();
		const calls = backend(() => [decision(1), { ...decision(2), question: 2 }, decision(3)]);
		const decisions = createProjectDecisions(calls);
		await decisions.read(PROJECT);
		expect(calls.query).toHaveBeenCalledWith({ read: "decisions", project: PROJECT });
		expect(decisions.held(PROJECT)).toEqual({ decisions: [decision(1), decision(3)] });
	});

	it("is read once for every view that shows it, and again when one asks", async () => {
		const calls = backend(() => [decision(1)]);
		const decisions = createProjectDecisions(calls);
		const told = vi.fn();
		decisions.subscribe(told);
		expect(decisions.held(PROJECT)).toBeUndefined();
		decisions.ensure(PROJECT);
		decisions.ensure(PROJECT);
		await vi.waitFor(() => expect(told).toHaveBeenCalledTimes(1));
		expect(calls.query).toHaveBeenCalledTimes(1);
		await decisions.read(PROJECT);
		expect(calls.query).toHaveBeenCalledTimes(2);
		// Another project is its own list.
		decisions.ensure("/work/notes");
		expect(calls.query).toHaveBeenLastCalledWith({ read: "decisions", project: "/work/notes" });
	});

	it("is what the newest read says: an older one says nothing, and ends with the newest", async () => {
		const ends: ((value: unknown) => void)[] = [];
		const query = vi.fn(() => new Promise<unknown>((resolve) => ends.push(resolve)));
		const decisions = createProjectDecisions({ query, command: vi.fn() });
		const older = decisions.read(PROJECT);
		const newer = decisions.read(PROJECT);
		let olderEnded = false;
		void older.then(() => {
			olderEnded = true;
		});
		ends[0]?.(answered([decision(1)]));
		await new Promise((done) => setTimeout(done, 0));
		expect(olderEnded).toBe(false);
		expect(decisions.held(PROJECT)).toBeUndefined();
		ends[1]?.(answered([decision(1), decision(2)]));
		await older;
		expect(decisions.held(PROJECT)?.decisions).toEqual([decision(1), decision(2)]);
		await newer;
		// One that ends after the newest says nothing either.
		const late = decisions.read(PROJECT);
		const last = decisions.read(PROJECT);
		ends[3]?.(answered([decision(3)]));
		await last;
		ends[2]?.(answered([]));
		await late;
		expect(decisions.held(PROJECT)?.decisions).toEqual([decision(3)]);
	});

	it("says a keep was taken only once the list holds it, when two keep at once", async () => {
		let list: TeamDecision[] = [];
		const ends: (() => void)[] = [];
		const query = vi.fn(() => {
			const now = list;
			return new Promise<unknown>((resolve) => ends.push(() => resolve(answered(now))));
		});
		const command = vi.fn(async (change: unknown) => {
			const { seq } = change as { seq: number };
			const number = list.length + 1;
			list = [...list, decision(number, { seq })];
			return { schemaVersion: 1, reply: { reply: "decided", number } };
		});
		const decisions = createProjectDecisions({ query, command });
		const first = decisions.keep("dm-1", 4, PROJECT);
		await vi.waitFor(() => expect(query).toHaveBeenCalledTimes(1));
		const second = decisions.keep("dm-1", 6, PROJECT);
		await vi.waitFor(() => expect(query).toHaveBeenCalledTimes(2));
		// The first read, from before the second keep, ends first.
		ends[0]?.();
		let firstEnded = false;
		void first.then(() => {
			firstEnded = true;
		});
		await new Promise((done) => setTimeout(done, 0));
		expect(firstEnded).toBe(false);
		ends[1]?.();
		await first;
		expect(decisions.held(PROJECT)?.decisions?.map((each) => each.seq)).toEqual([4, 6]);
		await second;
	});

	it("keeps the list it had when a read fails, and says why", async () => {
		let fails = false;
		const query = vi.fn(async () => {
			if (fails) throw new Error("hub down");
			return answered([decision(1)]);
		});
		const decisions = createProjectDecisions({ query, command: vi.fn() });
		await decisions.read(PROJECT);
		fails = true;
		await decisions.read(PROJECT);
		expect(decisions.held(PROJECT)?.decisions).toEqual([decision(1)]);
		expect(decisions.held(PROJECT)?.notice).toBeDefined();
	});

	it("keeps an answer and reads the list again before it says so", async () => {
		let list = [decision(1)];
		const calls = backend(
			() => list,
			() => {
				list = [decision(1), decision(2)];
				return { reply: "decided", number: 2 };
			},
		);
		const decisions = createProjectDecisions(calls);
		await decisions.read(PROJECT);
		const kept = await decisions.keep("dm-1", 4, PROJECT);
		expect(calls.command).toHaveBeenCalledWith({ do: "keep_decision", conversation: "dm-1", seq: 4 });
		expect(kept).toEqual({ taken: true, number: 2 });
		expect(decisions.held(PROJECT)?.decisions).toEqual([decision(1), decision(2)]);
	});

	it("names the oldest decision a keep pushed out", async () => {
		const calls = backend(
			() => [],
			() => ({ reply: "decided", number: 21, left: decision(1) }),
		);
		expect(await createProjectDecisions(calls).keep("dm-1", 42, PROJECT)).toEqual({
			taken: true,
			number: 21,
			left: decision(1),
		});
	});

	it("says what the backend refused, and changes nothing then", async () => {
		const command = vi.fn(async () => ({
			schemaVersion: 1,
			refused: { refused: "invalid_decision", why: "not_answered_on_its_card" },
		}));
		const query = vi.fn(async () => answered([]));
		const decisions = createProjectDecisions({ query, command });
		expect(await decisions.keep("dm-1", 4, PROJECT)).toEqual({
			taken: false,
			notice: { reason: "invalid_decision.not_answered_on_its_card" },
		});
		expect(await decisions.remove(decision(1))).toEqual({
			taken: false,
			notice: { reason: "invalid_decision.not_answered_on_its_card" },
		});
		expect(query).not.toHaveBeenCalled();
		// A reply this build can't read is not taken for a keep.
		const odd = createProjectDecisions({ query, command: vi.fn(async () => ({ reply: { reply: "decided" } })) });
		expect(await odd.keep("dm-1", 4, PROJECT)).toEqual({ taken: false, notice: { reason: "unreadable" } });
	});

	it("takes a decision away at once, and the read after says what stands", async () => {
		let list = [decision(1), decision(2)];
		const ends: (() => void)[] = [];
		const query = vi.fn(async () => {
			const now = list;
			if (ends.length > 0 || calls.command.mock.calls.length > 0) await new Promise<void>((end) => ends.push(end));
			return answered(now);
		});
		const calls = {
			query,
			command: vi.fn(async () => {
				list = [decision(2)];
				return { schemaVersion: 1, reply: { reply: "done" } };
			}),
		};
		const decisions = createProjectDecisions(calls);
		await decisions.read(PROJECT);
		expect(await decisions.remove(decision(1))).toEqual({ taken: true });
		expect(calls.command).toHaveBeenCalledWith({ do: "remove_decision", number: 1 });
		// Gone before the backend's list comes back.
		expect(decisions.held(PROJECT)?.decisions).toEqual([decision(2)]);
		for (const end of ends) end();
		await vi.waitFor(() => expect(query).toHaveBeenCalledTimes(2));
		expect(decisions.held(PROJECT)?.decisions).toEqual([decision(2)]);
	});
});

describe("a project's name", () => {
	it("is its repository's folder, from the Git directory its worktrees share", () => {
		expect(projectName("/Users/mina/dure/.git")).toBe("dure");
		expect(projectName("C:\\Users\\mina\\dure\\.git")).toBe("dure");
		expect(projectName("/srv/git/tools.git")).toBe("tools");
		expect(projectName("/work/dure/.git/modules/hmux")).toBe("hmux");
	});

	it("is the folder itself outside Git", () => {
		expect(projectName("/Users/mina/notes")).toBe("notes");
		expect(projectName("/Users/mina/notes/")).toBe("notes");
		expect(projectName("/")).toBe("/");
	});
});

describe("the project a conversation asks for", () => {
	it("is the one its newest question named", () => {
		const asked = (project?: string) => ({ ask: { state: "answered" as const, ...(project ? { project } : {}) } });
		expect(askedProject([asked("/a/.git"), asked("/b/.git"), {}, asked()])).toBe("/b/.git");
		expect(askedProject([{}, asked()])).toBeUndefined();
		expect(askedProject(undefined)).toBeUndefined();
	});
});
