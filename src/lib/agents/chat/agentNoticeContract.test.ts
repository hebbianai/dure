import { describe, expect, it } from "vitest";
import { hasOnlyKeys, asRecord as record } from "@/lib/payloadGuards";
import { token } from "./agentConversationGuards";
import { parseAgentNoticeV1 } from "./agentNoticeContract";
import { parseTurnFailureReason } from "./turnFailureReason";

/** A move to Codex as the backend writes it (#2857): the same JSON the Rust
 * test `a_move_to_another_provider_names_the_provider_and_no_account` pins. */
const PROVIDER_MOVE = {
	kind: "account_move",
	parts: [],
	revision: "account-move",
	stoppedBy: "usage_limit",
	provider: "codex",
	fromProvider: "claude",
	summary: "Moved to Codex after a usage limit. The agent continues.",
} as const;

/** The released app's reading of a notice: `parseAgentNoticeV1` as main had
 * it at 271ba7b179, copied as a fixture with its account-move branch (other
 * kinds read as unknown here). */
function releasedParseAgentNoticeV1(value: unknown) {
	const notice = record(value);
	if (!notice) return undefined;
	const { summary, ...rest } = notice;
	let known: object | undefined;
	if (
		rest.kind === "account_move" &&
		hasOnlyKeys(rest, ["kind", "parts", "revision", "stoppedBy"]) &&
		token(rest.revision) &&
		Array.isArray(rest.parts) &&
		rest.parts.length === 0
	) {
		const stoppedBy = parseTurnFailureReason(
			typeof rest.stoppedBy === "string" ? rest.stoppedBy : undefined,
		);
		known = {
			kind: "account_move",
			revision: rest.revision,
			...(stoppedBy ? { stoppedBy } : {}),
		};
	}
	if (known || !token(summary)) return known;
	return {
		kind: "other",
		summary,
		revision: token(notice.revision) ? notice.revision : "unknown",
	};
}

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
		expect(parseAgentNoticeV1(PROVIDER_MOVE)).toEqual({
			kind: "account_move",
			revision: "account-move",
			stoppedBy: "usage_limit",
			provider: "codex",
			fromProvider: "claude",
		});
		// One an earlier Dure stored doesn't name the provider it left.
		const { fromProvider: _, ...earlier } = PROVIDER_MOVE;
		expect(parseAgentNoticeV1(earlier)).toEqual({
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
		// A provider belongs to an account move alone; elsewhere the notice
		// reads by its summary, never as its kind.
		expect(
			parseAgentNoticeV1({
				kind: "child_results",
				parts: [{ agentId: null, name: "builder", outcome: "turn_completed" }],
				revision: "child-result",
				provider: "codex",
				summary: "builder finished.",
			}),
		).toEqual({
			kind: "other",
			revision: "child-result",
			summary: "builder finished.",
		});
	});

	it("is read by the released app as its summary, which every provider move keeps", () => {
		expect(releasedParseAgentNoticeV1(PROVIDER_MOVE)).toEqual({
			kind: "other",
			revision: "account-move",
			summary: PROVIDER_MOVE.summary,
		});
		// The fixture is main's reading: a plain account move still reads as one.
		const { provider: _provider, fromProvider: _from, ...accountMove } = PROVIDER_MOVE;
		expect(releasedParseAgentNoticeV1(accountMove)).toEqual({
			kind: "account_move",
			revision: "account-move",
			stoppedBy: "usage_limit",
		});
		// Without its summary the released app would drop it: the backend
		// writes none such (`validate_written`).
		const { summary: _summary, ...unsummarized } = PROVIDER_MOVE;
		expect(releasedParseAgentNoticeV1(unsummarized)).toBeUndefined();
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
