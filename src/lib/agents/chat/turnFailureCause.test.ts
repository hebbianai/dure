import { describe, expect, it } from "vitest";
import type { AgentTimelineRowV1 } from "@/lib/agents/chat/agentConversationTypes";
import {
	latestTurnFailure,
	turnFailureCause,
	withChosenLogin,
} from "@/lib/agents/chat/turnFailureCause";
import { DELIVERY_UNCONFIRMED_WORDS } from "@/lib/agents/chat/unconfirmedDelivery";

function row(
	sequence: number,
	clientMessageId: string | null,
	body: AgentTimelineRowV1["item"]["body"],
): AgentTimelineRowV1 {
	return {
		cursor: { epoch: "timeline-1", sequence },
		item: {
			itemId: `item-${sequence}`,
			turnId: null,
			clientMessageId,
			providerMessageId: null,
			body,
			createdAtMs: sequence,
		},
	};
}

const words =
	"API Error: 400 Claude Code 2.1.234 does not support this model; version 2.1.290 or newer is required.";
// What the backend records for a failed turn: the cause, the provider's
// words, then the failure itself, all naming the failed prompt.
const failedTurn = [
	row(1, "message-1", {
		type: "provider_evidence",
		namespace: "provider.claude",
		kind: "turn_failure_cause",
		value: { error: "unknown", status: 400, requiredRuntimeVersion: "2.1.290" },
	}),
	row(2, "message-1", {
		type: "error",
		code: "provider_assistant_error",
		message: words,
	}),
	row(3, "message-1", {
		type: "lifecycle",
		state: "turn_failed",
		detail: "provider_error",
	}),
];

describe("turnFailureCause", () => {
	it("reads the failed turn's cause rows and nothing from another prompt", () => {
		expect(turnFailureCause(failedTurn, "message-1")).toEqual({
			error: "unknown",
			status: 400,
			words,
			requiredRuntimeVersion: "2.1.290",
		});
		expect(turnFailureCause(failedTurn, "message-2")).toBeUndefined();
		expect(turnFailureCause(failedTurn, null)).toBeUndefined();
	});

	it.each(["provider_error", "usage_limit", "codex_app_server_error"])(
		"takes a %s error row as the failure's words",
		(code) => {
			const said = row(2, "message-1", { type: "error", code, message: "The quota is used up." });
			expect(turnFailureCause([said], "message-1")?.words).toBe("The quota is used up.");
		},
	);

	it.each(["approval_closed", "input_unconfirmed"])("leaves a %s row where it stands", (code) => {
		const other = row(2, "message-1", { type: "error", code, message: "Something else." });
		expect(turnFailureCause([other], "message-1")).toBeUndefined();
	});

	it("keeps the words of a failure whose provider reported no class", () => {
		expect(turnFailureCause(failedTurn.slice(1), "message-1")).toEqual({
			error: null,
			status: null,
			words,
			requiredRuntimeVersion: null,
		});
	});
});

describe("latestTurnFailure", () => {
	it("projects the provider's cause from the loaded rows", () => {
		expect(
			latestTurnFailure(
				{
					itemId: "item-3",
					createdAtMs: 3,
					reason: "provider_error",
					userInput: "finish this",
				},
				failedTurn,
			),
		).toEqual({
			itemId: "item-3",
			createdAtMs: 3,
			reason: "provider_error",
			cause: {
				error: "unknown",
				status: 400,
				words,
				requiredRuntimeVersion: "2.1.290",
			},
		});
	});

	it("names the failure's login by the ID its account is listed under", () => {
		const failure = latestTurnFailure({
			itemId: "failed-1",
			createdAtMs: 10,
			reason: "usage_limit",
			userInput: null,
			login: { provider: "claude", credentialId: "folder-name" },
		});
		const choiceOf = (id: string) => (id === "folder-name" ? { id: "account-1" } : undefined);
		expect(withChosenLogin(failure, "claude", choiceOf)?.login?.credentialId).toBe("account-1");
		// Another provider's accounts, and a login that is listed no more.
		expect(withChosenLogin(failure, "codex", choiceOf)).toBe(failure);
		expect(withChosenLogin(failure, "claude", () => undefined)?.login?.credentialId).toBe("folder-name");
	});

	it("does not invent a cause or a failure the store and page lack", () => {
		expect(latestTurnFailure(null)).toBeUndefined();
		expect(latestTurnFailure(undefined)).toBeUndefined();
		expect(
			latestTurnFailure({
				itemId: "failed-1",
				createdAtMs: 10,
				reason: "usage_limit",
				userInput: null,
			}),
		).toEqual({ itemId: "failed-1", createdAtMs: 10, reason: "usage_limit" });
	});
});

describe("a turn whose message nobody confirmed (#4817)", () => {
	const started = row(1, "message-1", { type: "lifecycle", state: "turn_started", detail: null });
	const asked = row(2, "message-1", { type: "message", role: "user", markdown: "finish this" });
	const saysSo = (message: string = DELIVERY_UNCONFIRMED_WORDS) =>
		row(3, "message-1", { type: "error", code: "agent_conversation_turn_unconfirmed", message });
	const failed = row(4, "message-1", { type: "lifecycle", state: "turn_failed", detail: "provider_error" });
	const latest = { itemId: "item-4", createdAtMs: 4, reason: "provider_error", userInput: "finish this" } as const;

	it("is unconfirmed by the row the backend writes before it closes the turn", () => {
		expect(latestTurnFailure(latest, [started, asked, saysSo(), failed])?.cause?.unconfirmed).toBe(true);
	});

	it("is a failure without that row, and where the provider said why", () => {
		expect(latestTurnFailure(latest, [started, asked, failed])).toEqual({
			itemId: "item-4",
			createdAtMs: 4,
			reason: "provider_error",
		});
		expect(turnFailureCause([...failedTurn, saysSo()], "message-1")?.unconfirmed).toBeUndefined();
		expect(turnFailureCause([saysSo()], "message-2")).toBeUndefined();
	});

	it("is unconfirmed still once the message was deleted and that row reads so (#5097)", () => {
		const deleted = (value: Record<string, unknown>) =>
			({ type: "provider_evidence", namespace: "dure.delivery", kind: "deleted", value }) as const;
		const gone = row(2, "message-1", deleted({ clientMessageId: "message-1", message: true }));
		const saidSo = row(3, "message-1", deleted({ clientMessageId: "message-1", unconfirmed: true }));
		expect(latestTurnFailure(latest, [started, gone, saidSo, failed])?.cause?.unconfirmed).toBe(true);
		// The row that tells of the delete says nothing of the delivery.
		const told = row(5, "message-1", deleted({ clientMessageId: "message-1" }));
		expect(turnFailureCause([gone, told], "message-1")).toBeUndefined();
	});

	it("leaves a cloud's own words to the row that has them", () => {
		const cloud = saysSo("Claude did not confirm delivery. Check Claude before sending again.");
		expect(turnFailureCause([cloud], "message-1")).toBeUndefined();
	});
});
