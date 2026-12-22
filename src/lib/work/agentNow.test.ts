import { afterEach, describe, expect, it } from "vitest";
import { currentLang, setLang } from "@/lib/i18n";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { resolveAgentState } from "@/lib/agents/agentStateModel";
import { agentNow, rowAgentNow, unansweredSinceMs, workedFor } from "./agentNow";

const running = (programStatus: HmuxAgentRuntimeState["programStatus"]) => ({
	lifecycle: "running" as const,
	programStatus,
});

describe("agentNow", () => {
	it("says an agent works or connects, as its mark names it, since the person's message waits for its answer", () => {
		expect(agentNow("working", { askedAtMs: 1_000 })).toEqual({ kind: "responding", display: "working", sinceMs: 1_000 });
		expect(agentNow("connecting")).toEqual({ kind: "responding", display: "connecting" });
	});

	it("keeps counting once the agent wrote back and works on: since its Host showed the running turn start", () => {
		const turn = { ...running(undefined), activity: "working" as const };
		expect(agentNow("working", { runtime: turn, observed: true, activityAtMs: 5_000 })).toEqual({
			kind: "responding",
			display: "working",
			sinceMs: 5_000,
		});
		// The person's wait never starts over at a later turn.
		expect(agentNow("working", { runtime: turn, observed: true, askedAtMs: 1_000, activityAtMs: 5_000 })).toMatchObject({
			sinceMs: 1_000,
		});
	});

	it("dates no turn its Host doesn't show running under a live stream", () => {
		const turn = { ...running(undefined), activity: "working" as const };
		// A Chat has no Host runtime, and its activity time moves with its words.
		expect(agentNow("working", { activityAtMs: 5_000 })).toEqual({ kind: "responding", display: "working" });
		expect(agentNow("working", { runtime: turn, observed: false, activityAtMs: 5_000 })).not.toHaveProperty("sinceMs");
		// Work a finished turn left is no running turn, nor is a session that ended.
		for (const runtime of [
			{ ...turn, backgroundWork: true as const },
			{ ...turn, activity: "waiting" as const },
			{ ...turn, lifecycle: "exited" as const },
		]) {
			expect(agentNow("working", { runtime, observed: true, activityAtMs: 5_000 })).not.toHaveProperty("sinceMs");
		}
	});

	it("says its Host has had no sign of activity for long, as the pane's badge does, and only from a live stream", () => {
		const progress = (progress_unconfirmed: boolean) =>
			({ progress_unconfirmed }) as NonNullable<HmuxAgentRuntimeState["progress"]>;
		const quiet = { ...running(undefined), activity: "working" as const, progress: progress(true) };
		expect(agentNow("working", { runtime: quiet, observed: true })).toEqual({
			kind: "responding",
			display: "working",
			unconfirmed: true,
		});
		expect(agentNow("working", { runtime: quiet, observed: false })).not.toHaveProperty("unconfirmed");
		expect(agentNow("working", { runtime: { ...quiet, progress: progress(false) }, observed: true })).not.toHaveProperty(
			"unconfirmed",
		);
		expect(agentNow("working", { runtime: { ...quiet, activity: "waiting" }, observed: true })).not.toHaveProperty(
			"unconfirmed",
		);
	});

	/** The Host settles a turn its account's limit stopped as an error, also
	 * beside work the turn left: nothing answers until the limit resets or
	 * the agent moves to another account (#2662). */
	it("never says an agent responds once its turn settled on its account's limit", () => {
		for (const backgroundWork of [false, true]) {
			const display = resolveAgentState({
				heuristic: "working",
				hmux: { lifecycle: "running", activity: "waiting", attention: "error", backgroundWork },
			});
			expect(display).toBe("error");
			expect(agentNow(display)).toEqual({ kind: "waits", display: "error" });
		}
	});

	it("repeats what a working program reports, only while a live stream supports it", () => {
		const runtime = running({ state: "working", message: "Reading src/​main.ts" });
		const works = { kind: "responding", display: "working" };
		expect(agentNow("working", { runtime, observed: true })).toEqual({ ...works, reported: "Reading src/main.ts" });
		expect(agentNow("working", { runtime, observed: false })).toEqual(works);
		// An exited runtime or a report of anything but work says nothing more.
		expect(agentNow("working", { runtime: { ...runtime, lifecycle: "exited" }, observed: true })).toEqual(works);
		expect(agentNow("working", { runtime: running({ state: "idle", message: "Idle" }), observed: true })).toEqual(works);
	});

	it("names each wait for the person as its mark does, with the program's words when they say something", () => {
		const asks = running({ state: "blocked", blocked_kind: "question", message: "Which branch?" });
		expect(agentNow("input", { runtime: asks, observed: true })).toEqual({
			kind: "waits",
			display: "input",
			reported: "Which branch?",
		});
		expect(agentNow("input", { runtime: asks, observed: false })).toEqual({ kind: "waits", display: "input" });
		// A label for the state is not words for the person.
		const labelled = running({ state: "blocked", blocked_kind: "permission", message: "dialog open" });
		expect(agentNow("blocked", { runtime: labelled, observed: true })).toEqual({
			kind: "waits",
			display: "blocked",
		});
		for (const display of ["error", "signedOut"] as const) {
			expect(agentNow(display)).toEqual({ kind: "waits", display });
		}
	});

	it("tells an ended session from one it can't reach, and says nothing at rest", () => {
		expect(agentNow("exited")).toEqual({ kind: "away", display: "exited" });
		expect(agentNow("unknown")).toEqual({ kind: "away", display: "unknown" });
		expect(agentNow("waiting")).toBeUndefined();
	});
});

describe("rowAgentNow (#3407)", () => {
	const idle = { words: true, mine: false, wordsWait: false, unreachable: false };

	it("says a session ended in place of the person's newest words, and that their message waits", () => {
		expect(rowAgentNow(agentNow("exited"), { ...idle, mine: true })).toEqual({ kind: "notRunning", messageWaits: true, inPlace: true });
		// Earlier words of the agent's unread, the person's own are the newest.
		expect(rowAgentNow(agentNow("exited"), { ...idle, mine: true, wordsWait: true })).toEqual({
			kind: "notRunning",
			messageWaits: true,
			inPlace: true,
		});
		// An exit its Host reported stays one while its backend is away.
		expect(rowAgentNow(agentNow("exited"), { ...idle, mine: true, unreachable: true })).toMatchObject({ kind: "notRunning" });
	});

	it("keeps an ended agent's own last words, and says it in their place only where the row has none", () => {
		expect(rowAgentNow(agentNow("exited"), idle)).toEqual({ kind: "notRunning", messageWaits: false, inPlace: false });
		expect(rowAgentNow(agentNow("exited"), { ...idle, wordsWait: true })).toEqual({ kind: "notRunning", messageWaits: false, inPlace: false });
		expect(rowAgentNow(agentNow("exited"), { ...idle, words: false })).toEqual({ kind: "notRunning", messageWaits: false, inPlace: true });
	});

	it("says its computer can't be reached only where its backend is said to reach nothing, and never calls it ended", () => {
		const away = { ...idle, unreachable: true };
		expect(rowAgentNow(agentNow("unknown"), away)).toEqual({ kind: "unreached", messageWaits: false, inPlace: true });
		expect(rowAgentNow(agentNow("unknown"), { ...away, mine: true })).toEqual({ kind: "unreached", messageWaits: true, inPlace: true });
		// The agent's words that wait for the person stay.
		expect(rowAgentNow(agentNow("unknown"), { ...away, wordsWait: true })).toEqual({ kind: "unreached", messageWaits: false, inPlace: false });
		// A session this window hasn't seen yet reads unknown too.
		expect(rowAgentNow(agentNow("unknown"), idle)).toBeUndefined();
		expect(rowAgentNow(agentNow("unknown"), { ...idle, mine: true })).toBeUndefined();
	});

	it("says an agent whose provider exited on its own exited unexpectedly, whatever its last state read", () => {
		const alone = { ...idle, exitedAlone: true };
		expect(rowAgentNow(agentNow("exited"), { ...alone, mine: true })).toEqual({
			kind: "exitedUnexpectedly",
			messageWaits: true,
			inPlace: true,
		});
		expect(rowAgentNow(agentNow("exited"), alone)).toEqual({ kind: "exitedUnexpectedly", messageWaits: false, inPlace: false });
		// The process its last state came from is gone.
		expect(rowAgentNow(agentNow("working"), { ...alone, words: false })).toEqual({
			kind: "exitedUnexpectedly",
			messageWaits: false,
			inPlace: true,
		});
	});

	it("says a working agent works unless its own words wait for the person, and nothing for a wait its mark names, a turn at rest or an agent this app doesn't run", () => {
		expect(rowAgentNow(agentNow("working", { askedAtMs: 1_000 }), idle)).toEqual({ kind: "responding", display: "working", sinceMs: 1_000 });
		expect(rowAgentNow(agentNow("working"), { ...idle, wordsWait: true })).toBeUndefined();
		for (const display of ["blocked", "input", "error", "signedOut", "waiting"] as const) {
			expect(rowAgentNow(agentNow(display), idle)).toBeUndefined();
		}
		expect(rowAgentNow(null, idle)).toBeUndefined();
		expect(rowAgentNow(undefined, { ...idle, mine: true })).toBeUndefined();
	});
});

describe("workedFor", () => {
	const minute = 60_000;
	const shown = currentLang();
	afterEach(() => setLang(shown));

	it("says the time in the reader's language", () => {
		setLang("ko");
		expect(workedFor(0, 10 * minute)).toBe("10분");
		expect(workedFor(0, 65 * minute)).toBe("1시간 5분");
	});

	it("is the line's time without its seconds, and nothing in the first minute or with no start", () => {
		setLang("en");
		expect(workedFor(0, 59_000)).toBe("");
		expect(workedFor(0, minute)).toBe("1 min");
		expect(workedFor(0, 9 * minute + 59_000)).toBe("9 min");
		expect(workedFor(0, 65 * minute)).toBe("1 hr 5 min");
		expect(workedFor(undefined, 65 * minute)).toBe("");
		// A clock that reads before the start shows nothing, never a negative time.
		expect(workedFor(minute, 0)).toBe("");
	});
});

describe("unansweredSinceMs", () => {
	const said = (author: string, createdAtMs: number, threadRoot?: number) => ({
		author,
		createdAtMs,
		...(threadRoot === undefined ? {} : { threadRoot }),
	});

	it("is when the person's newest message was sent, while nothing answers it", () => {
		expect(unansweredSinceMs([said("agent", 1), said("me", 2), said("me", 3)], "me")).toBe(3);
		// A reply in a thread is not the conversation's newest message.
		expect(unansweredSinceMs([said("me", 2), said("agent", 3, 1)], "me")).toBe(2);
	});

	it("is nothing once the agent spoke last, or before any message", () => {
		expect(unansweredSinceMs([said("me", 2), said("agent", 3)], "me")).toBeUndefined();
		expect(unansweredSinceMs([], "me")).toBeUndefined();
		expect(unansweredSinceMs(undefined, "me")).toBeUndefined();
	});
});
