import { describe, expect, it } from "vitest";
import {
	cloudTurnFailure,
	parseTurnFailureReason,
	presentTurnFailure,
	turnFailureRowCopy,
	stoppedByLimit,
	type TurnFailureCause,
	type TurnFailureReason,
} from "@/lib/agents/chat/turnFailureReason";

describe("parseTurnFailureReason", () => {
	it("accepts only the shared vocabulary", () => {
		expect(parseTurnFailureReason("usage_limit")).toBe("usage_limit");
		expect(parseTurnFailureReason("runtime_replaced")).toBe("runtime_replaced");
		expect(parseTurnFailureReason("Usage limit reached")).toBeUndefined();
		expect(parseTurnFailureReason(null)).toBeUndefined();
	});
});

const cause = (
	error: string | null,
	status: number | null,
	words: string | null,
	requiredRuntimeVersion: string | null = null,
): TurnFailureCause => ({ error, status, words, requiredRuntimeVersion });

describe("presentTurnFailure", () => {
	it("offers recoveries by reason alone only for credential-class reasons", () => {
		const recoveries = (reason: Parameters<typeof presentTurnFailure>[0]) =>
			presentTurnFailure(reason).recoveries;
		expect(recoveries("usage_limit")).toEqual(["switch_account"]);
		expect(recoveries("rate_limit")).toEqual(["switch_account"]);
		expect(recoveries("authentication_failed")).toEqual([
			"sign_in",
			"switch_account",
		]);
		expect(recoveries("provider_error")).toEqual([]);
		expect(recoveries("context_window_exceeded")).toEqual([]);
	});

	it("asks for the step a cloud waits for, and keeps its words for after Not now", () => {
		const step = (code: string, reason: TurnFailureReason) =>
			presentTurnFailure(reason, {
				error: null,
				status: null,
				requiredRuntimeVersion: null,
				words: cloudTurnFailure(code) ?? null,
			});
		expect(step("cloud_sign_in", "authentication_failed")).toMatchObject({
			copy: "agents.chat.turnFailure.authenticationFailed",
			detail: { key: "work.cloud.signIn" },
			asks: "agents.chat.cloudStep.signIn",
			recoveries: ["sign_in", "switch_account", "retry"],
		});
		expect(step("cloud_environment_unavailable", "provider_error")).toMatchObject({
			detail: { key: "work.cloud.publish" },
			asks: "agents.chat.cloudStep.environment",
			recoveries: ["set_up_environment", "retry"],
		});
		expect(step("cloud_turn_failed", "provider_error").asks).toBeUndefined();
	});

	// A transient cause may pass by itself, so it offers to send the message
	// again; the others would fail the same way.
	it("words a provider error by the provider's own cause, as Claude reports each shape", () => {
		const tooNew =
			"API Error: 400 Claude Code 2.1.234 does not support this model; version 2.1.290 or newer is required.";
		const missingModel =
			"There's an issue with the selected model (claude-qa).";
		const refused = "API Error: 400 messages: text content blocks must be non-empty";
		for (const [given, copy, detail, recoveries, passing] of [
			// The runtime is Dure's: Dure's sentence names it, Claude's words stay.
			[
				cause("unknown", 400, tooNew, "2.1.290"),
				"agents.chat.turnFailure.runtimeOutdated",
				tooNew,
				["choose_model", "check_updates"],
			],
			[
				cause("unknown", 400, refused),
				"agents.chat.turnFailure.requestRejected",
				refused,
				["choose_model"],
			],
			[
				cause("model_not_found", 404, missingModel),
				"agents.chat.turnFailure.modelUnavailable",
				`HTTP 404 · ${missingModel}`,
				["choose_model"],
			],
			[
				cause(
					"server_error",
					null,
					"API Error: Connection dropped (ECONNRESET)",
				),
				"agents.chat.turnFailure.connectionLost",
				"API Error: Connection dropped (ECONNRESET)",
				["retry"],
				"agents.recovery.fault.connectionLost",
			],
			[
				cause(null, 408, null),
				"agents.chat.turnFailure.connectionLost",
				"HTTP 408",
				["retry"],
				"agents.recovery.fault.connectionLost",
			],
			[
				cause("server_error", 529, "API Error: 529 Overloaded."),
				"agents.chat.turnFailure.providerUnavailable",
				"API Error: 529 Overloaded.",
				["retry"],
				"agents.recovery.fault.overloaded",
			],
			[
				cause(null, 502, null),
				"agents.chat.turnFailure.providerUnavailable",
				"HTTP 502",
				["retry"],
				"agents.recovery.fault.serverError",
			],
			// Claude's class alone says nothing more: Dure's generic sentence
			// leads and the raw words stay.
			[
				cause("unknown", null, "API Error: socket hang up"),
				"agents.chat.turnFailure.providerError",
				"API Error: socket hang up",
				[],
			],
		] as const) {
			expect(presentTurnFailure("provider_error", given)).toEqual({
				copy,
				detail,
				recoveries,
				// What it says while Dure goes on by itself (#4529).
				passing,
			});
		}
	});

	// The sentence says the limit was reached; the status that refused the
	// turn says nothing more to a person (#2790).
	it("words a usage limit without the HTTP status that refused the turn", () => {
		const words = "You've hit your weekly limit · resets 12:05pm (UTC)";
		expect(
			presentTurnFailure("usage_limit", cause("rate_limit", 429, words)),
		).toEqual({
			copy: "agents.chat.turnFailure.usageLimit",
			atLimit: true,
			detail: words,
			recoveries: ["switch_account"],
		});
		expect(
			presentTurnFailure("usage_limit", cause("rate_limit", 429, null)).detail,
		).toBeNull();
		expect(
			presentTurnFailure("rate_limit", cause("rate_limit", 429, null)).detail,
		).toBe("HTTP 429");
	});

	it("says a used-up quota is the model's when the provider says only that (#1925)", () => {
		expect(presentTurnFailure("usage_limit", cause("model_quota_exhausted", null, null))).toEqual({
			copy: "agents.chat.turnFailure.thisModelLimit",
			atLimit: true,
			detail: null,
			recoveries: ["switch_account"],
		});
		// Still where a reading says when, but not that other models have room.
		expect(
			stoppedByLimit(
				presentTurnFailure("usage_limit", cause("model_quota_exhausted", null, null)),
				{ resetsAtMs: Date.UTC(2026, 11, 29) },
				"en",
				Date.UTC(2026, 11, 28),
			),
		).toMatchObject({
			copy: "agents.chat.turnFailure.thisModelLimit",
			atLimit: true,
			detail: { key: "agents.chat.turnFailure.resets" },
		});
	});

	it("keeps a credential reason's sentence and recoveries, with the provider's words", () => {
		const words =
			"Failed to authenticate. API Error: 401 OAuth token has expired.";
		expect(
			presentTurnFailure(
				"authentication_failed",
				cause("authentication_failed", 401, words),
			),
		).toEqual({
			copy: "agents.chat.turnFailure.authenticationFailed",
			detail: words,
			recoveries: ["sign_in", "switch_account"],
		});
	});
});

describe("a limit Dure knows (#4493)", () => {
	const words = "You've hit your Opus limit · resets Dec 29 at 6pm";
	const said = presentTurnFailure("rate_limit", cause("rate_limit", null, words));
	const now = new Date(2026, 11, 27, 9).getTime();
	const resetsAtMs = new Date(2026, 11, 29, 18).getTime();

	it("names its model, and offers another one after the account", () => {
		expect(stoppedByLimit(said, { model: "Opus" }, "en", now)).toEqual({
			copy: "agents.chat.turnFailure.modelLimit",
			vars: { model: "Opus" },
			atLimit: true,
			detail: words,
			recoveries: ["switch_account", "choose_model"],
		});
	});

	it("says when it resets in the reader's language, and keeps the provider's words", () => {
		const read = stoppedByLimit(said, { resetsAtMs }, "ko", now);
		expect(read).toMatchObject({ copy: "agents.chat.turnFailure.usageLimit", said: words, recoveries: ["switch_account"] });
		expect(read.detail).toEqual({
			key: "agents.chat.turnFailure.resets",
			vars: { time: expect.stringMatching(/^12월 29일 .*6:00$/) },
		});
		const today = new Date(2026, 11, 27, 18).getTime();
		expect(stoppedByLimit(said, { resetsAtMs: today }, "ko", now).detail).toMatchObject({ vars: { time: expect.stringMatching(/^\D*6:00$/) } });
	});
});

describe("a turn whose message nobody confirmed (#4817)", () => {
	const nothing = { error: null, status: null, words: null, requiredRuntimeVersion: null };

	it("says that its delivery is not confirmed, and offers what a plain failure offers", () => {
		expect(presentTurnFailure("provider_error", { ...nothing, unconfirmed: true })).toEqual({
			copy: "work.conversations.deliveryUnconfirmed",
			detail: null,
			unconfirmed: true,
			recoveries: presentTurnFailure("provider_error").recoveries,
		});
		expect(turnFailureRowCopy("provider_error", { ...nothing, unconfirmed: true })).toBe(
			"work.conversations.deliveryUnconfirmed",
		);
	});

	it("leaves every other failure its own words", () => {
		expect(presentTurnFailure("provider_error")).toEqual({
			copy: "agents.chat.turnFailure.providerError",
			detail: null,
			recoveries: [],
		});
	});
});
