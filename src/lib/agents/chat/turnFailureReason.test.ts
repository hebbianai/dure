import { describe, expect, it } from "vitest";
import {
	continuationTimeLabel,
	parseTurnFailureReason,
	presentTurnFailure,
	type TurnFailureCause,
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

	it("words a provider error by the provider's own cause, as Claude reports each shape", () => {
		const tooNew =
			"API Error: 400 Claude Code 2.1.234 does not support this model; version 2.1.290 or newer is required.";
		const missingModel =
			"There's an issue with the selected model (claude-qa).";
		const refused = "API Error: 400 messages: text content blocks must be non-empty";
		for (const [given, copy, detail, recoveries] of [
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
				[],
			],
			[
				cause("server_error", 529, "API Error: 529 Overloaded."),
				"agents.chat.turnFailure.providerUnavailable",
				"API Error: 529 Overloaded.",
				[],
			],
			[
				cause(null, 502, null),
				"agents.chat.turnFailure.providerUnavailable",
				"HTTP 502",
				[],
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
			});
		}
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

describe("continuationTimeLabel", () => {
	it("reads as a clock time today and adds the weekday on another day", () => {
		const now = new Date(2026, 10, 26, 1, 0).getTime();
		const today = new Date(2026, 10, 26, 3, 10).getTime();
		const tomorrow = new Date(2026, 10, 27, 3, 10).getTime();
		expect(continuationTimeLabel(today, "en", now)).toBe("3:10 AM");
		expect(continuationTimeLabel(tomorrow, "en", now)).toBe("Fri 3:10 AM");
	});
});
