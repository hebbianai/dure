import { describe, expect, it } from "vitest";
import { parseAgentNoticeV1 } from "./agentNoticeContract";

const remote = {
	kind: "remote_message",
	parts: [],
	revision: "remote-message",
	sender: {
		label: "an agent on build-box",
		remote: {
			profileId: "build-box",
			agentId: "agent-remote-1",
			name: "claude-3",
		},
	},
};

describe("Dure's notice of a message from an agent on another backend", () => {
	it("reads who it is from, typed, or a relay's claim by label alone", () => {
		expect(parseAgentNoticeV1(remote)).toEqual({
			kind: "remote_message",
			revision: "remote-message",
			sender: remote.sender,
		});
		expect(
			parseAgentNoticeV1({
				...remote,
				sender: { label: "an agent on build-box, via a linked computer" },
			}),
		).toEqual({
			kind: "remote_message",
			revision: "remote-message",
			sender: { label: "an agent on build-box, via a linked computer" },
		});
	});

	it("takes nothing it can't read", () => {
		for (const notice of [
			{ ...remote, parts: [{ agentId: null, name: "x", outcome: "exited" }] },
			{ ...remote, sender: undefined },
			{ ...remote, sender: { label: "" } },
			{ ...remote, sender: { ...remote.sender, host: "build.example.test" } },
			{
				...remote,
				sender: { ...remote.sender, remote: { profileId: "build-box" } },
			},
			{ ...remote, extra: true },
		]) {
			expect(parseAgentNoticeV1(notice)).toBeUndefined();
		}
	});
});

describe("Dure's notice in a v10 read", () => {
	it("reads today's kinds with their summary, and a move by why it stopped", () => {
		expect(
			parseAgentNoticeV1({ ...remote, summary: "A message from an agent on build-box." }),
		).toEqual(parseAgentNoticeV1(remote));
		expect(
			parseAgentNoticeV1({
				kind: "account_move",
				parts: [],
				revision: "account-move",
				summary: "Moved to another account. The agent continues.",
			}),
		).toEqual({ kind: "account_move", revision: "account-move" });
	});

	it("reads a move to another provider with the provider, and one it doesn't know by its summary", () => {
		const summary = "Moved to Codex after a usage limit. The agent continues.";
		expect(
			parseAgentNoticeV1({
				kind: "account_move",
				parts: [],
				revision: "account-move",
				stoppedBy: "usage_limit",
				provider: "codex",
				summary,
			}),
		).toEqual({
			kind: "account_move",
			revision: "account-move",
			stoppedBy: "usage_limit",
			provider: "codex",
		});
		expect(
			parseAgentNoticeV1({
				kind: "account_move",
				parts: [],
				revision: "account-move",
				provider: "a-later-provider",
				summary: "Moved to Later. The agent continues.",
			}),
		).toEqual({
			kind: "other",
			revision: "account-move",
			summary: "Moved to Later. The agent continues.",
		});
	});

	it("draws a kind or shape it doesn't know by its summary, and nothing without one", () => {
		const summary = "Something a later Dure says.";
		for (const notice of [
			{ kind: "a_later_kind", parts: [], revision: "later-1", summary },
			{ ...remote, extra: true, revision: "later-1", summary },
			{ kind: "account_move", parts: [{}], revision: "later-1", summary },
		]) {
			expect(parseAgentNoticeV1(notice)).toEqual({
				kind: "other",
				revision: "later-1",
				summary,
			});
		}
		for (const notice of [
			{ kind: "a_later_kind", parts: [], revision: "later-1" },
			{ kind: "a_later_kind", summary: "" },
			{ kind: "a_later_kind", summary: "Two\nlines." },
			{ kind: "a_later_kind", summary: "x".repeat(513) },
		]) {
			expect(parseAgentNoticeV1(notice)).toBeUndefined();
		}
	});
});
