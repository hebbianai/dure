import { afterEach, describe, expect, it } from "vitest";
import { currentLang, setLang } from "@/lib/i18n";
import type { DureAgentActivityV1 } from "@/lib/ipc/dureAgentActivity";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { resolveAgentState } from "@/lib/agents/agentStateModel";
import { agentFixture } from "@/test/agentFixtures";
import { agentNow, reportedError, unansweredSinceMs, workedFor } from "./agentNow";

const running = (programStatus: HmuxAgentRuntimeState["programStatus"]) => ({
	lifecycle: "running" as const,
	programStatus,
});

describe("agentNow", () => {
	it("dates a manual compaction without inventing a turn", () => {
		const runtime = { ...running(undefined), activity: "waiting" as const, compactingSinceUnixMs: 123 };
		expect(agentNow("waiting", { runtime })).toEqual({ kind: "responding", display: "working", compactingSinceMs: 123 });
		expect(agentNow("waiting", { runtime, observed: false })).toBeUndefined();
	});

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

	it("only dates silence for a live foreground turn without a more specific wait", () => {
		const runtime = { ...running(undefined), activity: "working" as const, quietSinceUnixMs: 500 };
		expect(agentNow("working", { runtime, observed: true })).toMatchObject({ quietSinceMs: 500 });
		for (const facts of [
			{ runtime, observed: false },
			{ runtime: { ...runtime, backgroundWork: true as const } },
			{ runtime: { ...runtime, compactingSinceUnixMs: 123 } },
			{ runtime, heavyTurnWait: { ahead: 1, sinceMs: 456 } },
		]) {
			expect(agentNow("working", facts)).not.toHaveProperty("quietSinceMs");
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

	it("keeps a working report on one line and cuts it at 280 complete code points", () => {
		const message = `  Run\r\n"a"\u202e\0\u200b\u2028${"🌱".repeat(500)}`;
		const report = (text: string) => agentNow("working", { runtime: running({ state: "working", message: text }) });
		expect(report(message)).toMatchObject({ reported: `Run "a" ${"🌱".repeat(271)}…` });
		expect(report("\u0600\ufe0f")).not.toHaveProperty("reported");
		expect(report("⚠️ Retrying ⚠︎")).toMatchObject({ reported: "⚠️ Retrying ⚠︎" });
		const full = "🌱".repeat(280);
		expect(report(`${full} \n\u200b`)).toMatchObject({ reported: full });
		expect(report(`${full}!`)).toMatchObject({ reported: `${"🌱".repeat(279)}…` });
		expect(report("\u3164\u200b  ")).not.toHaveProperty("reported");
		expect(report("A\ud800B\u{e0100}")).toMatchObject({ reported: "AB" });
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

	it("says of a failed turn since when, and the limit that stopped it, and of no other wait (#4550)", () => {
		expect(agentNow("error", { error: { sinceMs: 5 } })).toEqual({ kind: "waits", display: "error", stop: { sinceMs: 5 } });
		expect(agentNow("error", { error: {}, recovery: { limitResetsAtMs: 9 } })).toEqual({
			kind: "waits",
			display: "error",
			stop: { limitResetsAtMs: 9 },
		});
		expect(agentNow("blocked", { error: { sinceMs: 5 }, recovery: { limitResetsAtMs: 9 } })).toEqual({ kind: "waits", display: "blocked" });
	});

	it("says when its backend continues it, only while it waits for that (#4550)", () => {
		const recovery = { continuesAtMs: 9 };
		expect(agentNow("waiting", { recovery, error: {} })).toEqual({ kind: "continues", atMs: 9 });
		// A person continued it and it finished before the wait was read again.
		expect(agentNow("waiting", { recovery })).toBeUndefined();
		// It works again, ended, or can't be reached: the wait says nothing of it.
		expect(agentNow("working", { recovery })).toEqual({ kind: "responding", display: "working" });
		expect(agentNow("exited", { recovery })).toEqual({ kind: "away", display: "exited" });
		expect(agentNow("unknown", { recovery })).toEqual({ kind: "away", display: "unknown" });
	});

	it("reads the error from the agent's own Host, or from a Chat's backend alone (#4550)", () => {
		const error = { attention: "error", attentionSinceUnixMs: 5 } as HmuxAgentRuntimeState;
		const terminal = agentFixture({ id: "a", sessionId: "s" });
		const chat = agentFixture({
			id: "a",
			sessionId: "s",
			interactionProfile: { schemaVersion: 1, kind: "structured_protocol", backendProfileId: "here", interactionSessionId: "i" },
		});
		const said = (activity: object) =>
			({ agentId: "a", interactionSessionId: "i", attention: "error", ...activity }) as DureAgentActivityV1;
		const state = (sessions: Record<string, HmuxAgentRuntimeState>, tiers = {}) => ({
			sessionAgentRuntimeState: sessions,
			structuredAgentRuntimeTiers: tiers,
		});
		expect(reportedError(terminal, state({ s: error }))).toEqual({ sinceMs: 5 });
		expect(reportedError(terminal, state({ s: { ...error, attention: "none" } }))).toBeUndefined();
		// The terminal it was before says nothing of a Chat, nor does another backend's agent of the same id.
		expect(reportedError(chat, state({ s: error }))).toBeUndefined();
		expect(reportedError(chat, state({}, { there: { a: said({}) } }))).toBeUndefined();
		expect(reportedError(chat, state({}, { here: { a: said({}) } }))).toEqual({});
		expect(reportedError(chat, state({}, { here: { a: said({ attentionSinceUnixMs: 5 }) } }))).toEqual({ sinceMs: 5 });
		expect(reportedError(chat, state({}, { here: { a: said({ interactionSessionId: "before" }) } }))).toBeUndefined();
		expect(reportedError(chat, state({}, { here: { a: said({ wait: { kind: "resume" } }) } }))).toEqual({ promptWaits: true });
		// Why the turn failed, from either.
		expect(reportedError(terminal, state({ s: { ...error, turnFailure: "rate_limit" } }))).toEqual({ sinceMs: 5, reason: "rate_limit" });
		const turnFailure = { reason: "provider_error", cause: { error: "overloaded", status: 529, words: null, requiredRuntimeVersion: null } };
		expect(reportedError(chat, state({}, { here: { a: said({ turnFailure }) } }))).toEqual(turnFailure);
	});

	it("says that it connects to switch account", () => {
		const recovery = { switchingAccount: true } as const;
		expect(agentNow("connecting", { recovery })).toEqual({ kind: "responding", display: "connecting", switchingAccount: true });
		expect(agentNow("working", { recovery })).not.toHaveProperty("switchingAccount");
	});

	it("tells an ended session from one it can't reach, and says nothing at rest", () => {
		expect(agentNow("exited")).toEqual({ kind: "away", display: "exited" });
		expect(agentNow("unknown")).toEqual({ kind: "away", display: "unknown" });
		expect(agentNow("waiting")).toBeUndefined();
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

describe("agentNow heavyTurnWait", () => {
	const wait = { program: "cargo", ahead: 2, sinceMs: 1_700_000_000_000 } as const;

	it("carries heavyTurnWait while working or waiting and suppresses unconfirmed progress", () => {
		const progress = {
			progress_unconfirmed: true,
		} as NonNullable<HmuxAgentRuntimeState["progress"]>;
		const observedWorking = agentNow("working", {
			observed: true,
			runtime: {
				lifecycle: "running",
				activity: "working",
				progress,
			},
			heavyTurnWait: wait,
		});
		expect(observedWorking).toMatchObject({ kind: "responding", display: "working", heavyTurnWait: wait });
		expect(observedWorking).not.toHaveProperty("unconfirmed");
		expect(agentNow("waiting", { heavyTurnWait: wait })).toEqual({
			kind: "responding",
			display: "working",
			heavyTurnWait: wait,
		});
	});

	it("never hides approval, error, recovery continuation, compacting, or exit behind a heavyTurnWait", () => {
		expect(agentNow("blocked", { heavyTurnWait: wait })).toEqual({
			kind: "waits",
			display: "blocked",
		});
		expect(agentNow("error", { heavyTurnWait: wait })).toEqual({
			kind: "waits",
			display: "error",
		});
		expect(agentNow("exited", { heavyTurnWait: wait })).toEqual({
			kind: "away",
			display: "exited",
		});
		expect(
			agentNow("waiting", {
				error: { sinceMs: 5, reason: "rate_limit" },
				recovery: { continuesAtMs: 1_800_000_000_000 },
				heavyTurnWait: wait,
			}),
		).toEqual({
			kind: "continues",
			atMs: 1_800_000_000_000,
		});
		expect(
			agentNow("working", {
				chat: { compactingSinceUnixMs: 1_700_000_000_000 },
				heavyTurnWait: wait,
			}),
		).toEqual({
			kind: "responding",
			display: "working",
			compactingSinceMs: 1_700_000_000_000,
		});
	});
});
