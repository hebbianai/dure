import { describe, expect, it } from "vitest";
import { agentNow } from "./agentNow";
import { rowAgentNow } from "./rowAgentNow";

describe("rowAgentNow (#3407)", () => {
	const idle = { words: true, messageWaits: false, wordsWait: false, unreachable: false };

	it("says a session ended in place of the person's newest words, and that their message waits", () => {
		expect(rowAgentNow(agentNow("exited"), { ...idle, messageWaits: true })).toEqual({ kind: "notRunning", messageWaits: true, inPlace: true });
		// Earlier words of the agent's unread, the person's own are the newest.
		expect(rowAgentNow(agentNow("exited"), { ...idle, messageWaits: true, wordsWait: true })).toEqual({
			kind: "notRunning",
			messageWaits: true,
			inPlace: true,
		});
		// An exit its Host reported stays one while its backend is away.
		expect(rowAgentNow(agentNow("exited"), { ...idle, messageWaits: true, unreachable: true })).toMatchObject({ kind: "notRunning" });
	});

	it("says only that it isn't running where it received the person's message and never answered (#4436)", () => {
		const received = { ...idle, unanswered: true };
		expect(rowAgentNow(agentNow("exited"), received)).toEqual({ kind: "notRunning", messageWaits: false, inPlace: true });
		// Its work on that message shows, whatever else is unread.
		expect(rowAgentNow(agentNow("working"), { ...received, wordsWait: true })).toMatchObject({ kind: "responding" });
	});

	it("keeps an ended agent's own last words, and says it in their place only where the row has none", () => {
		expect(rowAgentNow(agentNow("exited"), idle)).toEqual({ kind: "notRunning", messageWaits: false, inPlace: false });
		expect(rowAgentNow(agentNow("exited"), { ...idle, wordsWait: true })).toEqual({ kind: "notRunning", messageWaits: false, inPlace: false });
		expect(rowAgentNow(agentNow("exited"), { ...idle, words: false })).toEqual({ kind: "notRunning", messageWaits: false, inPlace: true });
	});

	it("says its computer can't be reached only where its backend is said to reach nothing, and never calls it ended", () => {
		const away = { ...idle, unreachable: true };
		expect(rowAgentNow(agentNow("unknown"), away)).toEqual({ kind: "unreached", messageWaits: false, inPlace: true });
		expect(rowAgentNow(agentNow("unknown"), { ...away, messageWaits: true })).toEqual({ kind: "unreached", messageWaits: true, inPlace: true });
		// The agent's words that wait for the person stay.
		expect(rowAgentNow(agentNow("unknown"), { ...away, wordsWait: true })).toEqual({ kind: "unreached", messageWaits: false, inPlace: false });
		// A session this window hasn't seen yet reads unknown too.
		expect(rowAgentNow(agentNow("unknown"), idle)).toBeUndefined();
		expect(rowAgentNow(agentNow("unknown"), { ...idle, messageWaits: true })).toBeUndefined();
	});

	it("says an agent whose provider exited on its own exited unexpectedly, whatever its last state read", () => {
		const alone = { ...idle, exitedAlone: true };
		expect(rowAgentNow(agentNow("exited"), { ...alone, messageWaits: true })).toEqual({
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

	it("says since when an agent rests, also where its state isn't known yet, unless its provider then exited on its own (#3928)", () => {
		for (const display of ["exited", "unknown"] as const) {
			expect(rowAgentNow(agentNow(display, { restingSinceMs: 5 }), idle)).toEqual({
				kind: "notRunning",
				messageWaits: false,
				inPlace: false,
				restingSinceMs: 5,
			});
			expect(rowAgentNow(agentNow(display, { restingSinceMs: 5 }), { ...idle, exitedAlone: true })).toEqual({
				kind: "exitedUnexpectedly",
				messageWaits: false,
				inPlace: false,
			});
		}
		// Its last turn had failed: that takes the words' place, unless the
		// person's message waits to wake it or a question is open (#4550).
		const failed = agentNow("exited", { restingSinceMs: 5, restsAfterFailure: true });
		expect(rowAgentNow(failed, { ...idle, wordsWait: true })).toMatchObject({ kind: "notRunning", inPlace: true, restsAfterFailure: true });
		for (const more of [{ messageWaits: true }, { asks: true }, { exitedAlone: true }])
			expect(rowAgentNow(failed, { ...idle, ...more })).not.toHaveProperty("restsAfterFailure");
		// Awake again before the list is read anew.
		expect(rowAgentNow(agentNow("working", { restingSinceMs: 5 }), idle)).toEqual({ kind: "responding", display: "working" });
	});

	it("says a working agent works unless its own words wait for the person, and nothing for a wait its mark names, a turn at rest or an agent this app doesn't run", () => {
		expect(rowAgentNow(agentNow("working", { askedAtMs: 1_000 }), idle)).toEqual({ kind: "responding", display: "working", sinceMs: 1_000 });
		expect(rowAgentNow(agentNow("working"), { ...idle, wordsWait: true })).toBeUndefined();
		for (const display of ["blocked", "input", "signedOut", "waiting"] as const) {
			expect(rowAgentNow(agentNow(display), idle)).toBeUndefined();
		}
		expect(rowAgentNow(null, idle)).toBeUndefined();
		expect(rowAgentNow(undefined, { ...idle, messageWaits: true })).toBeUndefined();
	});

	it("says a failed turn even over unread words, but never over a question of the agent's or an exit on its own (#4550)", () => {
		const failed = agentNow("error", { error: { sinceMs: 5 } });
		expect(rowAgentNow(failed, idle)).toEqual({ kind: "stopped", sinceMs: 5 });
		expect(rowAgentNow(failed, { ...idle, wordsWait: true })).toEqual({ kind: "stopped", sinceMs: 5 });
		expect(rowAgentNow(failed, { ...idle, wordsWait: true, asks: true })).toBeUndefined();
		expect(rowAgentNow(failed, { ...idle, exitedAlone: true })).toMatchObject({ kind: "exitedUnexpectedly" });
	});

	it("says when an agent continues by itself unless its own words wait for the person (#4550)", () => {
		const continues = agentNow("waiting", { error: {}, recovery: { continuesAtMs: 9 } });
		expect(rowAgentNow(continues, idle)).toEqual({ kind: "continues", atMs: 9 });
		expect(rowAgentNow(continues, { ...idle, wordsWait: true })).toBeUndefined();
		expect(rowAgentNow(continues, { ...idle, wordsWait: true, messageWaits: true })).toEqual({ kind: "continues", atMs: 9 });
	});
});
