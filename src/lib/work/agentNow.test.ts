import { describe, expect, it } from "vitest";
import type { HmuxAgentRuntimeState } from "@/lib/ipc/hmuxContracts";
import { resolveAgentState } from "@/lib/agents/agentStateModel";
import { agentNow, unansweredSinceMs } from "./agentNow";

const running = (programStatus: HmuxAgentRuntimeState["programStatus"]) => ({
	lifecycle: "running" as const,
	programStatus,
});

describe("agentNow", () => {
	it("says an agent responds while it works or connects, since the person's message waits for its answer", () => {
		expect(agentNow("working", { askedAtMs: 1_000 })).toEqual({ kind: "responding", sinceMs: 1_000 });
		expect(agentNow("connecting")).toEqual({ kind: "responding" });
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
		expect(agentNow("working", { runtime, observed: true })).toEqual({
			kind: "responding",
			reported: "Reading src/main.ts",
		});
		expect(agentNow("working", { runtime, observed: false })).toEqual({ kind: "responding" });
		// An exited runtime or a report of anything but work says nothing more.
		expect(agentNow("working", { runtime: { ...runtime, lifecycle: "exited" }, observed: true })).toEqual({
			kind: "responding",
		});
		expect(
			agentNow("working", { runtime: running({ state: "idle", message: "Idle" }), observed: true }),
		).toEqual({ kind: "responding" });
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
