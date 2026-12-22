import { describe, expect, it } from "vitest";
import { agentNow } from "./agentNow";
import { rowAgentNow } from "./rowAgentNow";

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
