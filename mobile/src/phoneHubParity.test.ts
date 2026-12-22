import { readFileSync } from "node:fs";
import { expect, it, vi } from "vitest";
import { chatItemNotice } from "./agentChatItemNotice";
import { limitedPlace } from "./chatOnlyScreen";
import { settleDelivery } from "./chatQueue";
import type { AgentPromptAnswer } from "./ipc";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(), Channel: class {} }));

/** The answers both sides read: with the facts of #2323, #2170 and #2340, and
 * from a computer that predates them. The Rust side checks the same file. */
const sample = JSON.parse(
	readFileSync(new URL("../../crates/dure-hub-protocol/testdata/phone-hub-parity-v1.json", import.meta.url), "utf8"),
);

const NOW = 1_700_000_000_000;

function read(side: "current" | "older") {
	const { prompt, catalog, timeline } = sample[side];
	const given = settleDelivery(
		{ text: "look", target: { terminalEpoch: "terminal-1" }, queuedAtMs: NOW },
		{ kind: "answer", answer: prompt as AgentPromptAnswer },
		NOW,
	);
	return {
		given,
		header: limitedPlace("MacBook", catalog.sessions[0].presentation, NOW),
		notices: timeline.timeline.queued.map((queued: { notice?: unknown }) => chatItemNotice(queued.notice)?.kind),
	};
}

it("reads the new facts of a current computer", () => {
	const { given, header, notices } = read("current");
	expect(given).toEqual({ kind: "returned", text: "look", reason: "rate_limited", retryAtMs: NOW + 10_000 });
	expect(header).toMatch(/^Limit reached · resets at .+ · MacBook$/);
	expect(notices).toEqual([undefined, "remote_message"]);
});

it("reads an older computer's answers as before", () => {
	const { given, header, notices } = read("older");
	expect(given).toEqual({ kind: "returned", text: "look", reason: "unavailable" });
	expect(header).toBe("MacBook");
	expect(notices).toEqual([undefined, undefined]);
});
